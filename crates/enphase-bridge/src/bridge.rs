//! The bridge's run loop.
//!
//! Two tasks share the work. The **driver**, spawned with `tokio::spawn`, polls
//! the rumqttc event loop without pause and forwards what it sees to the worker
//! over an unbounded channel, so it never waits on the worker. The **worker**
//! owns the gateway and the entity store: it polls on an interval, applies
//! commands one at a time and publishes. Gateway I/O happens only in the worker,
//! so a slow gateway never stops the event loop being polled.
//!
//! The driver owns the shared connection flag: it sets it on `ConnAck` and
//! clears it on the first error of an outage. The worker checks the flag before
//! every message and only ever queues with `try_publish`. It never parks inside
//! rumqttc's bounded request queue, which stops draining during an outage.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;

use rumqttc::{AsyncClient, Event, EventLoop, LastWill, MqttOptions, Packet, QoS};
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use tracing::{debug, info, warn};

use enphase_api::Envoy;
use enphase_api::auth::{Enlighten, EntrezForm, FileTokenStore, Token};

use crate::cli::{Args, Mode, TokenSource};
use crate::command::{self, Command, CommandContext};
use crate::discovery::discovery_messages;
use crate::entity::{EntityKey, EntitySpec, entities};
use crate::read::{ALL_SOURCES, Gateway, GatewayInfo, enumerate, gateway_info, read};
use crate::store::{EntityStore, PublishMessage};
use crate::topics::Topics;

/// The first reconnect delay after a broker error.
const MIN_BACKOFF: Duration = Duration::from_secs(1);
/// The longest reconnect delay.
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// Capacity of rumqttc's request queue.
///
/// The connection gate keeps the worker from publishing while the queue
/// cannot drain, so this only absorbs bursts.
const CLIENT_CAPACITY: usize = 256;
/// Wait between attempts to queue a message while the request queue is full.
const PUBLISH_RETRY_DELAY: Duration = Duration::from_millis(100);
/// Attempts to queue one message before the rest of its batch is dropped.
const PUBLISH_ATTEMPTS: u32 = 50;
/// MQTT keep-alive interval.
const KEEP_ALIVE: Duration = Duration::from_secs(30);

/// The MQTT seam the worker publishes through.
///
/// [`AsyncClient`] implements it at `QoS` 1; tests use a recording fake.
pub(crate) trait MqttClient {
    /// Queue one message without waiting for queue space.
    ///
    /// # Arguments
    ///
    /// * `message` - Topic, payload and retain flag.
    ///
    /// # Returns
    ///
    /// `Ok` once the client queued the message.
    ///
    /// # Errors
    ///
    /// Returns an error when the queue is full or closed.
    async fn publish(&self, message: PublishMessage) -> anyhow::Result<()>;

    /// Queue a subscription without waiting for queue space.
    ///
    /// # Arguments
    ///
    /// * `filter` - The topic filter.
    ///
    /// # Returns
    ///
    /// `Ok` once the client queued the subscription.
    ///
    /// # Errors
    ///
    /// Returns an error when the queue is full or closed.
    async fn subscribe(&self, filter: String) -> anyhow::Result<()>;
}

/// Both methods use rumqttc's `try_*` calls. The queue drains only while the
/// driver polls a live connection, so an awaited send could wait out a whole
/// outage, and from the driver itself it could never end.
impl MqttClient for AsyncClient {
    /// Queue one message at `QoS` 1 with `try_publish`.
    ///
    /// # Arguments
    ///
    /// * `message` - Topic, payload and retain flag.
    ///
    /// # Returns
    ///
    /// A future that is already complete.
    ///
    /// # Errors
    ///
    /// Returns an error when the request queue is full or closed.
    fn publish(&self, message: PublishMessage) -> impl Future<Output = anyhow::Result<()>> {
        core::future::ready(
            self.try_publish(
                message.topic,
                QoS::AtLeastOnce,
                message.retain,
                message.payload,
            )
            .map_err(anyhow::Error::from),
        )
    }

    /// Queue a subscription at `QoS` 1 with `try_subscribe`.
    ///
    /// # Arguments
    ///
    /// * `filter` - The topic filter.
    ///
    /// # Returns
    ///
    /// A future that is already complete.
    ///
    /// # Errors
    ///
    /// Returns an error when the request queue is full or closed.
    fn subscribe(&self, filter: String) -> impl Future<Output = anyhow::Result<()>> {
        core::future::ready(
            self.try_subscribe(filter, QoS::AtLeastOnce)
                .map_err(anyhow::Error::from),
        )
    }
}

/// A message from the driver to the worker.
#[derive(Debug)]
enum WorkerMsg {
    /// The broker acknowledged a (re)connection.
    Connected,
    /// The broker connection dropped; sent once per outage.
    Disconnected,
    /// A message arrived on a subscribed topic.
    Publish {
        /// Topic it arrived on.
        topic: String,
        /// Raw payload.
        payload: Vec<u8>,
        /// Whether the broker delivered it as a retained message.
        retain: bool,
    },
}

/// The worker's settings, taken from [`Args`].
#[derive(Debug, Clone)]
struct Settings {
    /// Whether to publish Home Assistant discovery.
    mode: Mode,
    /// Home Assistant's discovery prefix.
    discovery_prefix: String,
    /// Largest accepted export limit in watts.
    export_limit_max: f64,
    /// Attempts per command.
    command_retries: u32,
}

impl Settings {
    /// Take the worker's settings from the arguments.
    ///
    /// # Arguments
    ///
    /// * `args` - The parsed arguments.
    ///
    /// # Returns
    ///
    /// The settings.
    fn from_args(args: &Args) -> Self {
        Self {
            mode: args.mode,
            discovery_prefix: args.discovery_prefix.clone(),
            export_limit_max: args.export_limit_max,
            command_retries: args.command_retries,
        }
    }

    /// Home Assistant's birth topic.
    ///
    /// # Returns
    ///
    /// `<discovery_prefix>/status`.
    fn birth_topic(&self) -> String {
        format!("{}/status", self.discovery_prefix)
    }
}

/// Owns the gateway and the entity store; polls, applies commands, publishes.
struct Worker<C: MqttClient> {
    /// MQTT client to publish through.
    client: C,
    /// The enumerated gateway.
    gateway: Gateway,
    /// The gateway's identity.
    info: GatewayInfo,
    /// The entity table.
    specs: Vec<EntitySpec>,
    /// Serial numbers of the enumerated microinverters.
    serials: Vec<String>,
    /// The topic tree.
    topics: Topics,
    /// Last known state of every entity.
    store: EntityStore,
    /// Whether the broker connection is up, written only by the driver.
    /// Nothing is published while it is `false`.
    connected: Arc<AtomicBool>,
    /// Whether this worker has handled `Connected` since the last
    /// `Disconnected`. The driver sets `connected` before the worker dequeues
    /// `Connected`, so this keeps work that started during an outage from
    /// publishing ahead of the reconnect resync.
    session: bool,
    /// The worker's settings.
    settings: Settings,
}

impl<C: MqttClient> Worker<C> {
    /// Build a disconnected worker with every entity unknown.
    ///
    /// # Arguments
    ///
    /// * `client` - MQTT client to publish through.
    /// * `gateway` - The enumerated gateway.
    /// * `info` - The gateway's identity.
    /// * `topics` - The topic tree.
    /// * `connected` - The connection flag the driver maintains.
    /// * `settings` - The worker's settings.
    /// * `failure_threshold` - Consecutive failed reads before an entity goes offline.
    ///
    /// # Returns
    ///
    /// The worker.
    fn new(
        client: C,
        gateway: Gateway,
        info: GatewayInfo,
        topics: Topics,
        connected: Arc<AtomicBool>,
        settings: Settings,
        failure_threshold: u32,
    ) -> Self {
        let serials: Vec<String> = gateway
            .inverters
            .iter()
            .map(|inverter| inverter.serial().to_owned())
            .collect();
        let specs = entities(&serials, settings.export_limit_max);
        let store = EntityStore::new(specs.iter().map(|spec| spec.key.clone()), failure_threshold);
        Self {
            client,
            gateway,
            info,
            specs,
            serials,
            topics,
            store,
            connected,
            session: false,
            settings,
        }
    }

    /// React to one message from the driver.
    ///
    /// The driver has already flipped the connection flag for both
    /// `Connected` and `Disconnected`; these two messages open and close the
    /// worker's `session`, which gates every publish alongside the flag.
    /// `Connected` then publishes availability, info, discovery (HA mode) and
    /// every entity's state. A `Publish` is either Home Assistant's birth
    /// message or a command.
    ///
    /// # Arguments
    ///
    /// * `msg` - The message.
    async fn handle(&mut self, msg: WorkerMsg) {
        match msg {
            WorkerMsg::Connected => {
                self.session = true;
                self.publish(vec![
                    retained(self.topics.availability(), "online".to_owned()),
                    retained(self.topics.info(), self.info_json()),
                ])
                .await;
                self.publish_discovery().await;
                self.publish_state().await;
            }
            WorkerMsg::Disconnected => {
                self.session = false;
                debug!("broker disconnected; publishing paused");
            }
            WorkerMsg::Publish {
                topic,
                payload,
                retain,
            } => self.on_publish(&topic, &payload, retain).await,
        }
    }

    /// React to a message on a subscribed topic.
    ///
    /// Home Assistant's `online` birth message (HA mode) republishes discovery
    /// and state. A non-retained message on a command topic is applied; a
    /// retained one is ignored, so a stale command never replays on reconnect.
    /// Everything else, including the bridge's own state echoed back, is
    /// dropped.
    ///
    /// # Arguments
    ///
    /// * `topic` - Topic it arrived on.
    /// * `payload` - Raw payload.
    /// * `retain` - Whether the broker delivered it as retained.
    async fn on_publish(&mut self, topic: &str, payload: &[u8], retain: bool) {
        if self.settings.mode == Mode::Ha && topic == self.settings.birth_topic() {
            if payload == b"online" {
                self.publish_discovery().await;
                self.publish_state().await;
            }
        } else if let Some(key) = self.topics.parse_command(topic) {
            if retain {
                warn!(%topic, "ignoring a retained command; clear it on the broker");
            } else {
                self.command(&key, payload).await;
            }
        } else {
            debug!(%topic, "ignoring a message on a non-command topic");
        }
    }

    /// Parse and apply one command, then publish every entity's state.
    ///
    /// A failed write publishes the last-known-good state unchanged.
    ///
    /// # Arguments
    ///
    /// * `key` - The commanded entity.
    /// * `payload` - The raw command payload.
    async fn command(&mut self, key: &EntityKey, payload: &[u8]) {
        let ctx = CommandContext {
            export_limit_max: self.settings.export_limit_max,
            grid_profiles: self.store.grid_profiles(),
            inverter_serials: &self.serials,
        };
        match command::parse(key, payload, &ctx) {
            Ok(cmd) => {
                self.apply(&cmd).await;
                self.publish_state().await;
            }
            Err(reason) => warn!(entity = %key.path(), %reason, "dropping a command"),
        }
    }

    /// Write a command to the gateway and record the outcome.
    ///
    /// After a successful write the affected sources are read back; when every
    /// read-back fails the commanded values are recorded instead. Discovery is
    /// republished (HA mode) when the grid profile list changed. A failed write
    /// leaves the store untouched.
    ///
    /// # Arguments
    ///
    /// * `cmd` - The command.
    async fn apply(&mut self, cmd: &Command) {
        info!(?cmd, "applying a command");
        if let Err(error) = command::apply(&self.gateway, cmd, self.settings.command_retries).await
        {
            warn!(?cmd, error = %format!("{error:#}"), "command failed");
            return;
        }
        let readings = Box::pin(read(&self.gateway, cmd.sources())).await;
        if readings.values.values().all(Result::is_err) {
            self.store.record_optimistic(cmd.optimistic());
        } else if self.store.record(readings) {
            self.publish_discovery().await;
        }
    }

    /// Read every source, record it, and publish when connected.
    ///
    /// Discovery is republished (HA mode) when the grid profile list changed.
    async fn poll(&mut self) {
        let readings = Box::pin(read(&self.gateway, ALL_SOURCES)).await;
        if self.store.record(readings) {
            self.publish_discovery().await;
        }
        self.publish_state().await;
    }

    /// The `info` payload.
    ///
    /// # Returns
    ///
    /// `{"serial", "firmware", "part_number"}` as JSON text.
    fn info_json(&self) -> String {
        serde_json::json!({
            "serial": self.info.serial,
            "firmware": self.info.firmware,
            "part_number": self.info.part_number,
        })
        .to_string()
    }

    /// Publish every discovery config, in HA mode only.
    async fn publish_discovery(&self) {
        if self.settings.mode != Mode::Ha {
            return;
        }
        let messages = discovery_messages(
            &self.specs,
            &self.topics,
            &self.settings.discovery_prefix,
            &self.info,
            self.store.grid_profiles().unwrap_or_default(),
        );
        self.publish(messages).await;
    }

    /// Publish every entity's state and availability.
    async fn publish_state(&self) {
        self.publish(self.store.messages(&self.topics)).await;
    }

    /// Queue the bridge's `offline` availability once, when connected.
    async fn shutdown(&self) {
        if !self.is_connected() {
            return;
        }
        let offline = retained(self.topics.availability(), "offline".to_owned());
        if let Err(error) = self.client.publish(offline).await {
            debug!(%error, "could not queue the offline availability");
        }
    }

    /// Whether publishing is allowed.
    ///
    /// # Returns
    ///
    /// `true` when this worker has handled `Connected` and the driver still
    /// reports the connection up.
    fn is_connected(&self) -> bool {
        self.session && self.connected.load(Ordering::Acquire)
    }

    /// Publish `messages` in order, stopping as soon as the connection drops.
    ///
    /// Anything not published is resent by the full resync on the next
    /// `Connected`, or by the next poll.
    ///
    /// # Arguments
    ///
    /// * `messages` - Messages to publish.
    async fn publish(&self, messages: Vec<PublishMessage>) {
        for message in messages {
            if !self.is_connected() || !self.queue(message).await {
                return;
            }
        }
    }

    /// Queue one message, retrying while the request queue is full.
    ///
    /// Each retry sleeps outside rumqttc, so it re-checks the connection flag
    /// and gives up after [`PUBLISH_ATTEMPTS`].
    ///
    /// # Arguments
    ///
    /// * `message` - The message.
    ///
    /// # Returns
    ///
    /// `true` once queued; `false` when the connection dropped or the queue
    /// stayed full, and the rest of the batch should be dropped.
    async fn queue(&self, message: PublishMessage) -> bool {
        for _ in 0..PUBLISH_ATTEMPTS {
            match self.client.publish(message.clone()).await {
                Ok(()) => return true,
                Err(error) => debug!(topic = %message.topic, %error, "request queue full"),
            }
            tokio::time::sleep(PUBLISH_RETRY_DELAY).await;
            if !self.is_connected() {
                return false;
            }
        }
        warn!(
            topic = %message.topic,
            "the MQTT request queue stayed full; dropping the rest of the batch"
        );
        false
    }
}

/// A retained message.
///
/// # Arguments
///
/// * `topic` - Topic to publish on.
/// * `payload` - Payload text.
///
/// # Returns
///
/// The message with `retain` set.
const fn retained(topic: String, payload: String) -> PublishMessage {
    PublishMessage {
        topic,
        payload,
        retain: true,
    }
}

/// Run the worker until `shutdown` completes or the driver stops.
///
/// `shutdown` is raced against every poll and command as well as the wait
/// between them, so a hung gateway call never delays shutdown. A dropped poll
/// has not touched the store, since the store is updated only after the read
/// returns. A dropped command may have reached the gateway; the next start's
/// first poll reads back whatever the gateway holds.
///
/// # Arguments
///
/// * `worker` - The worker.
/// * `rx` - Messages from the driver.
/// * `poll_interval` - Time between polls.
/// * `shutdown` - Completes when the bridge should stop.
///
/// # Returns
///
/// `Ok` once `shutdown` completes.
///
/// # Errors
///
/// Returns an error when the driver stops first.
async fn run_worker<C>(
    mut worker: Worker<C>,
    mut rx: mpsc::UnboundedReceiver<WorkerMsg>,
    poll_interval: Duration,
    shutdown: impl Future<Output = ()>,
) -> anyhow::Result<()>
where
    C: MqttClient,
{
    let mut interval = tokio::time::interval(poll_interval);
    // A slow poll delays the next one; polls never overlap or burst.
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            biased;
            () = &mut shutdown => break,
            _ = interval.tick() => tokio::select! {
                biased;
                () = &mut shutdown => break,
                () = worker.poll() => {}
            },
            received = rx.recv() => match received {
                Some(msg) => tokio::select! {
                    biased;
                    () = &mut shutdown => break,
                    () = worker.handle(msg) => {}
                },
                None => anyhow::bail!("the MQTT driver stopped"),
            },
        }
    }
    info!("shutting down");
    // Best effort: the driver is aborted right after, so this may never reach
    // the broker. The Last Will is authoritative.
    worker.shutdown().await;
    Ok(())
}

/// Poll the MQTT event loop forever, forwarding events to the worker.
///
/// On every `ConnAck` it subscribes to `filters`, sets `connected` and sends
/// `Connected`. A subscription that cannot be queued stays pending and is
/// retried after every later event until it succeeds. On the first error of
/// an outage it clears `connected` before sending `Disconnected`, then backs
/// off 1 s doubling to 60 s. Every send is on an unbounded channel, so nothing
/// here waits on the worker. Returns when the worker has gone.
///
/// # Arguments
///
/// * `eventloop` - The rumqttc event loop.
/// * `client` - The client, for subscribing.
/// * `filters` - Topic filters to subscribe to on every connection.
/// * `connected` - The connection flag shared with the worker.
/// * `tx` - Channel to the worker.
async fn drive(
    mut eventloop: EventLoop,
    client: AsyncClient,
    filters: Vec<String>,
    connected: Arc<AtomicBool>,
    tx: mpsc::UnboundedSender<WorkerMsg>,
) {
    let mut backoff = MIN_BACKOFF;
    let mut pending: Vec<String> = Vec::new();
    loop {
        match eventloop.poll().await {
            Ok(event) => {
                let forward = forwarded(event);
                let connack = matches!(forward, Some(WorkerMsg::Connected));
                if connack {
                    backoff = MIN_BACKOFF;
                    pending.clone_from(&filters);
                }
                subscribe_pending(&client, &mut pending).await;
                if connack {
                    // After the subscriptions, so they are queued first.
                    connected.store(true, Ordering::Release);
                }
                if let Some(msg) = forward
                    && tx.send(msg).is_err()
                {
                    return;
                }
            }
            Err(error) => {
                warn!(%error, ?backoff, "MQTT connection error; reconnecting");
                if connected.swap(false, Ordering::AcqRel)
                    && tx.send(WorkerMsg::Disconnected).is_err()
                {
                    return;
                }
                tokio::time::sleep(backoff).await;
                backoff = backoff.saturating_mul(2).min(MAX_BACKOFF);
            }
        }
    }
}

/// The worker message for an event-loop event.
///
/// # Arguments
///
/// * `event` - An event from the event loop.
///
/// # Returns
///
/// `Connected` for a `ConnAck`, `Publish` for an incoming publish, `None`
/// for anything else.
fn forwarded(event: Event) -> Option<WorkerMsg> {
    match event {
        Event::Incoming(Packet::ConnAck(_)) => {
            info!("connected to the MQTT broker");
            Some(WorkerMsg::Connected)
        }
        Event::Incoming(Packet::Publish(publish)) => Some(WorkerMsg::Publish {
            topic: publish.topic,
            payload: publish.payload.to_vec(),
            retain: publish.retain,
        }),
        Event::Incoming(_) | Event::Outgoing(_) => None,
    }
}

/// Queue every pending subscription, keeping those the queue refused.
///
/// # Arguments
///
/// * `client` - The client.
/// * `pending` - Filters still to subscribe to; updated in place.
async fn subscribe_pending<C>(client: &C, pending: &mut Vec<String>)
where
    C: MqttClient,
{
    let mut refused = Vec::new();
    for filter in pending.drain(..) {
        if let Err(error) = client.subscribe(filter.clone()).await {
            debug!(%filter, %error, "subscribe not queued; retrying after the next event");
            refused.push(filter);
        }
    }
    *pending = refused;
}

/// Read a required argument, or name the missing one.
///
/// # Arguments
///
/// * `value` - The argument, if given.
/// * `name` - The flag and env var, for the error.
///
/// # Returns
///
/// The value.
///
/// # Errors
///
/// Returns an error naming the missing argument.
fn require<'arg>(value: Option<&'arg str>, name: &str) -> anyhow::Result<&'arg str> {
    value.ok_or_else(|| anyhow::anyhow!("missing required configuration: {name}"))
}

/// Build the authenticated [`Envoy`] the arguments describe.
///
/// The `enlighten` and `entrez-form` sources read the gateway serial from
/// `/info` (no token needed) when `--serial-number` is unset.
///
/// # Arguments
///
/// * `args` - The parsed arguments.
///
/// # Returns
///
/// The client, with the token cache attached when configured.
///
/// # Errors
///
/// Returns an error when a required argument is missing, the static token does
/// not parse, `/info` cannot be read, or the client cannot be built.
#[inline]
pub async fn build_envoy(args: &Args) -> anyhow::Result<Envoy> {
    let host = require(args.host.as_deref(), "--host (ENPHASE_GATEWAY_HOST)")?;
    let account = || -> anyhow::Result<(&str, &str)> {
        Ok((
            require(args.username.as_deref(), "--username (ENPHASE_USERNAME)")?,
            require(args.password.as_deref(), "--password (ENPHASE_PASSWORD)")?,
        ))
    };
    let unauthenticated = Envoy::builder().host(host);
    let mut builder = match args.token_source {
        TokenSource::Token => {
            let jwt = require(args.token.as_deref(), "--token (ENPHASE_TOKEN)")?;
            unauthenticated.token_provider(Token::parse(jwt)?)
        }
        TokenSource::Enlighten => {
            let (username, password) = account()?;
            let serial = gateway_serial(args, host).await?;
            unauthenticated.token_provider(Enlighten::new(username, password, serial))
        }
        TokenSource::EntrezForm => {
            let (username, password) = account()?;
            let site_name = require(args.site_name.as_deref(), "--site-name (ENPHASE_SITE_NAME)")?;
            let serial = gateway_serial(args, host).await?;
            unauthenticated.token_provider(
                EntrezForm::new(username, password, site_name, serial)
                    .commissioned(args.commissioned.unwrap_or(true)),
            )
        }
    };
    if let Some(path) = &args.token_cache {
        builder = builder.token_store(FileTokenStore::new(path.clone()));
    }
    Ok(builder.build()?)
}

/// The gateway serial: `--serial-number`, or else what `/info` reports.
///
/// # Arguments
///
/// * `args` - The parsed arguments.
/// * `host` - Gateway host.
///
/// # Returns
///
/// The serial.
///
/// # Errors
///
/// Returns an error when no serial is given and `/info` cannot be read.
async fn gateway_serial(args: &Args, host: &str) -> anyhow::Result<String> {
    match args.serial_number.clone() {
        Some(serial) => Ok(serial),
        None => Ok(gateway_info(&Envoy::builder().host(host).build()?)
            .await?
            .serial),
    }
}

/// Build the MQTT options, with the bridge availability as the Last Will.
///
/// # Arguments
///
/// * `args` - The parsed arguments.
/// * `topics` - The topic tree.
///
/// # Returns
///
/// The options.
fn mqtt_options(args: &Args, topics: &Topics) -> MqttOptions {
    let mut options = MqttOptions::new(
        args.mqtt_client_id.clone(),
        args.mqtt_host.clone(),
        args.mqtt_port,
    );
    options.set_keep_alive(KEEP_ALIVE);
    options.set_last_will(LastWill::new(
        topics.availability(),
        "offline",
        QoS::AtLeastOnce,
        true,
    ));
    match (&args.mqtt_username, &args.mqtt_password) {
        (Some(username), Some(password)) => {
            options.set_credentials(username.clone(), password.clone());
        }
        (Some(_), None) | (None, Some(_)) => {
            warn!("only one of MQTT username and password given; connecting anonymously");
        }
        (None, None) => {}
    }
    options
}

/// Complete on SIGINT or SIGTERM.
///
/// Falls back to SIGINT alone when the SIGTERM handler cannot be installed.
#[cfg(unix)]
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            warn!(%error, "cannot listen for Ctrl-C");
        }
    };
    match signal(SignalKind::terminate()) {
        Ok(mut terminate) => {
            tokio::select! {
                () = ctrl_c => {},
                _ = terminate.recv() => {},
            }
        }
        Err(error) => {
            warn!(%error, "cannot listen for SIGTERM; listening for Ctrl-C only");
            ctrl_c.await;
        }
    }
}

/// Complete on Ctrl-C.
#[cfg(not(unix))]
async fn shutdown_signal() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        warn!(%error, "cannot listen for Ctrl-C");
    }
}

/// Run the bridge until SIGINT or SIGTERM.
///
/// Reads the gateway's identity and enumerates it, then runs the MQTT driver
/// on its own task and the worker on this one. On shutdown the worker
/// publishes `offline` best-effort and the driver is aborted; the Last Will
/// marks the bridge offline after a crash or an abrupt exit.
///
/// # Arguments
///
/// * `args` - The parsed arguments.
///
/// # Returns
///
/// `Ok` after a shutdown signal.
///
/// # Errors
///
/// Returns an error when a required argument is missing, the gateway cannot be
/// identified or enumerated at startup, or the MQTT driver stops. Broker and
/// gateway failures after startup are logged and retried.
#[inline]
pub async fn run(args: Args) -> anyhow::Result<()> {
    let envoy = build_envoy(&args).await?;
    let info = gateway_info(&envoy).await?;
    let gateway = enumerate(envoy).await?;
    info!(
        serial = %info.serial,
        firmware = %info.firmware,
        inverters = gateway.inverters.len(),
        "gateway enumerated"
    );

    let topics = Topics::new(&args.topic_prefix);
    let settings = Settings::from_args(&args);
    let mut filters = vec![topics.command_filter()];
    if settings.mode == Mode::Ha {
        filters.push(settings.birth_topic());
    }
    let (client, eventloop) = AsyncClient::new(mqtt_options(&args, &topics), CLIENT_CAPACITY);
    let (tx, rx) = mpsc::unbounded_channel();
    let connected = Arc::new(AtomicBool::new(false));
    let worker = Worker::new(
        client.clone(),
        gateway,
        info,
        topics,
        Arc::clone(&connected),
        settings,
        args.poll_failure_threshold,
    );

    let driver = tokio::spawn(drive(eventloop, client, filters, connected, tx));
    let result = run_worker(
        worker,
        rx,
        Duration::from_secs(args.poll_interval),
        shutdown_signal(),
    )
    .await;
    driver.abort();
    // The JoinError is the abort itself, or a driver panic the worker already
    // reported as the driver stopping.
    drop(driver.await);
    result
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use core::time::Duration;
    use std::sync::Mutex;

    use pretty_assertions::assert_eq;
    use rstest::rstest;
    use tokio::sync::mpsc;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::bridge::{MqttClient, Settings, Worker, WorkerMsg, run_worker, subscribe_pending};
    use crate::cli::Mode;
    use crate::read::{enumerate, gateway_info};
    use crate::store::PublishMessage;
    use crate::test_support::{envoy_for, fixture_response, mount_fixture_set};
    use crate::topics::Topics;

    /// Records every publish and subscription.
    #[derive(Default)]
    struct RecordingClient {
        /// Every message published, in order.
        published: Mutex<Vec<PublishMessage>>,
        /// Cleared once this many messages have been published, like a
        /// driver seeing the connection drop mid-batch.
        drop_connection_after: Option<(usize, Arc<AtomicBool>)>,
        /// Subscriptions to refuse before accepting any.
        refused_subscriptions: AtomicU32,
        /// Every subscription accepted, in order.
        subscribed: Mutex<Vec<String>>,
    }

    impl RecordingClient {
        /// Drain the recorded publishes.
        ///
        /// # Returns
        ///
        /// Every message published since the last call.
        ///
        /// # Panics
        ///
        /// Panics when the lock is poisoned.
        fn take(&self) -> Vec<PublishMessage> {
            core::mem::take(&mut *self.published.lock().expect("lock is not poisoned"))
        }
    }

    impl MqttClient for RecordingClient {
        /// Record `message`, then clear the connection flag when the drop
        /// limit is reached.
        ///
        /// # Arguments
        ///
        /// * `message` - The message.
        ///
        /// # Returns
        ///
        /// A future that is already complete.
        ///
        /// # Errors
        ///
        /// Never fails.
        ///
        /// # Panics
        ///
        /// Panics when the lock is poisoned.
        fn publish(&self, message: PublishMessage) -> impl Future<Output = anyhow::Result<()>> {
            let mut published = self.published.lock().expect("lock is not poisoned");
            published.push(message);
            if let Some((limit, ref connected)) = self.drop_connection_after
                && published.len() >= limit
            {
                connected.store(false, Ordering::Release);
            }
            core::future::ready(Ok(()))
        }

        /// Record `filter`, unless subscriptions are still being refused.
        ///
        /// # Arguments
        ///
        /// * `filter` - The topic filter.
        ///
        /// # Returns
        ///
        /// A future that is already complete.
        ///
        /// # Errors
        ///
        /// Returns an error while `refused_subscriptions` is above zero.
        ///
        /// # Panics
        ///
        /// Panics when the lock is poisoned.
        fn subscribe(&self, filter: String) -> impl Future<Output = anyhow::Result<()>> {
            let refuse = self
                .refused_subscriptions
                .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
                .is_ok();
            if refuse {
                return core::future::ready(Err(anyhow::anyhow!("request queue full")));
            }
            self.subscribed
                .lock()
                .expect("lock is not poisoned")
                .push(filter);
            core::future::ready(Ok(()))
        }
    }

    /// A worker on the fixture gateway; mount overrides on `server` first.
    ///
    /// # Arguments
    ///
    /// * `server` - Mock gateway.
    /// * `mode` - Whether to publish Home Assistant discovery.
    ///
    /// # Returns
    ///
    /// A disconnected worker with a failure threshold of 3 and one attempt
    /// per command.
    ///
    /// # Panics
    ///
    /// Panics when the fixture gateway cannot be identified or enumerated.
    async fn worker(server: &MockServer, mode: Mode) -> Worker<RecordingClient> {
        mount_fixture_set(server).await;
        let envoy = envoy_for(server);
        let info = gateway_info(&envoy)
            .await
            .expect("fixture /info has a serial");
        let gateway = enumerate(envoy).await.expect("gateway enumerates");
        let settings = Settings {
            mode,
            discovery_prefix: "homeassistant".to_owned(),
            export_limit_max: 5000.0,
            command_retries: 1,
        };
        Worker::new(
            RecordingClient::default(),
            gateway,
            info,
            Topics::new("enphase"),
            Arc::new(AtomicBool::new(false)),
            settings,
            3,
        )
    }

    /// Flip the connection flag as the driver would, then deliver `msg`.
    ///
    /// # Arguments
    ///
    /// * `worker` - The worker.
    /// * `msg` - The message.
    async fn deliver(worker: &mut Worker<RecordingClient>, msg: WorkerMsg) {
        let up = !matches!(msg, WorkerMsg::Disconnected);
        worker.connected.store(up, Ordering::Release);
        Box::pin(worker.handle(msg)).await;
    }

    /// An incoming MQTT publish.
    ///
    /// # Arguments
    ///
    /// * `topic` - Topic it arrived on.
    /// * `payload` - Payload text.
    /// * `retain` - Whether the broker delivered it as retained.
    ///
    /// # Returns
    ///
    /// The worker message.
    fn publish(topic: &str, payload: &str, retain: bool) -> WorkerMsg {
        WorkerMsg::Publish {
            topic: topic.to_owned(),
            payload: payload.as_bytes().to_vec(),
            retain,
        }
    }

    /// Answer every PV limit write with `response`, expecting `times` of them.
    ///
    /// # Arguments
    ///
    /// * `server` - Mock gateway.
    /// * `response` - The gateway's answer.
    /// * `times` - Writes the test expects.
    async fn mount_pv_limit_write(server: &MockServer, response: ResponseTemplate, times: u64) {
        Mock::given(method("POST"))
            .and(path("/ivp/sc/pvlimit"))
            .respond_with(response)
            .expect(times)
            .mount(server)
            .await;
    }

    #[rstest]
    #[case::never_connected(vec![], false)]
    #[case::after_an_outage(vec![WorkerMsg::Connected, WorkerMsg::Disconnected], false)]
    #[case::conn_ack_before_first_connected(vec![], true)]
    #[case::conn_ack_before_reconnected(
        vec![WorkerMsg::Connected, WorkerMsg::Disconnected],
        true
    )]
    #[tokio::test]
    async fn stays_silent_while_disconnected(
        #[case] history: Vec<WorkerMsg>,
        #[case] driver_reports_connected: bool,
    ) {
        let server = MockServer::start().await;
        let mut worker = worker(&server, Mode::Ha).await;
        for msg in history {
            deliver(&mut worker, msg).await;
        }
        worker.client.take();
        worker
            .connected
            .store(driver_reports_connected, Ordering::Release);

        worker.poll().await;

        assert_eq!(worker.client.take(), Vec::new());
    }

    #[rstest]
    #[case::ha(Mode::Ha, true)]
    #[case::generic(Mode::Generic, false)]
    #[tokio::test]
    async fn connect_publishes_availability_discovery_then_state(
        #[case] mode: Mode,
        #[case] discovery: bool,
    ) {
        let server = MockServer::start().await;
        let mut worker = worker(&server, mode).await;
        worker.poll().await;

        deliver(&mut worker, WorkerMsg::Connected).await;

        let published = worker.client.take();
        assert_eq!(
            published.first(),
            Some(&PublishMessage {
                topic: "enphase/availability".to_owned(),
                payload: "online".to_owned(),
                retain: true,
            })
        );
        let last_discovery = published
            .iter()
            .rposition(|m| m.topic.starts_with("homeassistant/"));
        assert_eq!(last_discovery.is_some(), discovery);
        let production = published
            .iter()
            .position(|m| m.topic == "enphase/production")
            .expect("production state is published");
        assert_eq!(
            published.get(production).map(|m| m.payload.as_str()),
            Some("ON")
        );
        assert!(last_discovery.is_none_or(|index| index < production));
        assert!(published.iter().all(|m| m.retain));
    }

    #[tokio::test]
    async fn ha_birth_republishes_discovery() {
        let server = MockServer::start().await;
        let mut worker = worker(&server, Mode::Ha).await;
        deliver(&mut worker, WorkerMsg::Connected).await;
        worker.client.take();

        worker
            .handle(publish("homeassistant/status", "online", false))
            .await;

        assert!(
            worker
                .client
                .take()
                .iter()
                .any(|m| m.topic.starts_with("homeassistant/"))
        );
    }

    #[tokio::test]
    async fn ignores_retained_commands() {
        let server = MockServer::start().await;
        mount_pv_limit_write(&server, fixture_response("dpel-set"), 0).await;
        let mut worker = worker(&server, Mode::Ha).await;
        deliver(&mut worker, WorkerMsg::Connected).await;

        worker
            .handle(publish("enphase/pv_limit/set", "50", true))
            .await;
    }

    /// Requests the gateway received for `GET /ivp/sc/pvlimit`.
    ///
    /// # Arguments
    ///
    /// * `server` - Mock gateway.
    ///
    /// # Returns
    ///
    /// The count.
    ///
    /// # Panics
    ///
    /// Panics when the server is not recording requests.
    async fn pv_limit_reads(server: &MockServer) -> usize {
        server
            .received_requests()
            .await
            .expect("request recording is on")
            .iter()
            .filter(|r| r.method.as_str() == "GET" && r.url.path() == "/ivp/sc/pvlimit")
            .count()
    }

    #[rstest]
    #[case::publishes_the_read_back(None, fixture_response("dpel-set"), 3, "100")]
    #[case::read_back_fails_publishes_the_command(
        Some(ResponseTemplate::new(500)),
        fixture_response("dpel-set"),
        3,
        "50"
    )]
    #[case::write_fails_keeps_the_last_good_value(None, ResponseTemplate::new(500), 2, "100")]
    #[tokio::test]
    async fn command_republishes_pv_limit(
        #[case] read_after_command: Option<ResponseTemplate>,
        #[case] write: ResponseTemplate,
        #[case] reads: usize,
        #[case] expected: &str,
    ) {
        let server = MockServer::start().await;
        mount_pv_limit_write(&server, write, 1).await;
        if let Some(failure) = read_after_command {
            // The poll and the command's own read succeed; the read-back fails.
            Mock::given(method("GET"))
                .and(path("/ivp/sc/pvlimit"))
                .respond_with(fixture_response("pvlimit"))
                .up_to_n_times(2)
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/ivp/sc/pvlimit"))
                .respond_with(failure)
                .mount(&server)
                .await;
        }
        let mut worker = worker(&server, Mode::Ha).await;
        worker.poll().await;
        deliver(&mut worker, WorkerMsg::Connected).await;
        worker.client.take();

        worker
            .handle(publish("enphase/pv_limit/set", "50", false))
            .await;

        let published = worker.client.take();
        let pv_limit = published
            .iter()
            .find(|m| m.topic == "enphase/pv_limit")
            .map(|m| m.payload.as_str());
        assert_eq!(pv_limit, Some(expected));
        assert_eq!(pv_limit_reads(&server).await, reads);
    }

    #[rstest]
    #[case::mid_poll("GET", "/ivp/ss/dpel", "dpel-get", None)]
    #[case::mid_command(
        "POST",
        "/ivp/sc/pvlimit",
        "dpel-set",
        Some(publish("enphase/pv_limit/set", "50", false))
    )]
    #[tokio::test]
    async fn shutdown_interrupts_a_hung_gateway_call(
        #[case] verb: &str,
        #[case] route: &str,
        #[case] reply: &str,
        #[case] msg: Option<WorkerMsg>,
    ) {
        let server = MockServer::start().await;
        Mock::given(method(verb))
            .and(path(route))
            .respond_with(fixture_response(reply).set_delay(Duration::from_secs(600)))
            .mount(&server)
            .await;
        let worker = worker(&server, Mode::Ha).await;
        let (tx, rx) = mpsc::unbounded_channel();
        if let Some(command) = msg {
            tx.send(command).expect("the worker holds the receiver");
        }
        let shutdown = tokio::time::sleep(Duration::from_millis(200));

        let stopped = tokio::time::timeout(
            Duration::from_secs(5),
            run_worker(worker, rx, Duration::from_secs(3600), shutdown),
        )
        .await;

        assert!(matches!(stopped, Ok(Ok(()))), "{stopped:?}");
        let hung = server
            .received_requests()
            .await
            .expect("request recording is on")
            .iter()
            .any(|r| r.method.as_str() == verb && r.url.path() == route);
        assert!(hung, "{verb} {route} was never sent");
    }

    #[tokio::test]
    async fn disconnect_mid_batch_stops_publishing() {
        let server = MockServer::start().await;
        let mut worker = worker(&server, Mode::Ha).await;
        worker.client.drop_connection_after = Some((3, Arc::clone(&worker.connected)));

        deliver(&mut worker, WorkerMsg::Connected).await;

        assert_eq!(worker.client.take().len(), 3);
    }

    #[tokio::test]
    async fn refused_subscriptions_stay_pending_until_queued() {
        let client = RecordingClient {
            refused_subscriptions: AtomicU32::new(1),
            ..RecordingClient::default()
        };
        let mut pending = vec!["a/#".to_owned(), "b/status".to_owned()];

        subscribe_pending(&client, &mut pending).await;
        assert_eq!(pending, vec!["a/#".to_owned()]);

        subscribe_pending(&client, &mut pending).await;
        assert_eq!(pending, Vec::<String>::new());
        assert_eq!(
            *client.subscribed.lock().expect("lock is not poisoned"),
            vec!["b/status".to_owned(), "a/#".to_owned()]
        );
    }
}

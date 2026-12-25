//! Last known state and availability of every entity.
//!
//! [`EntityStore`] folds [`Readings`] and optimistic command results into one
//! retained-message snapshot. Entity availability follows each entity's own
//! read failures; the `reachability` entity follows whether the gateway
//! responded at all ([`Readings::responded`]).

use alloc::collections::BTreeMap;

use tracing::warn;

use crate::entity::{EntityKey, SiteKey};
use crate::read::{ReadError, Readings};
use crate::topics::Topics;

/// An MQTT message to publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishMessage {
    /// Topic to publish on.
    pub topic: String,
    /// Payload text.
    pub payload: String,
    /// Whether the broker retains the message.
    pub retain: bool,
}

/// Payload for an unknown value.
const UNKNOWN: &str = "None";

/// What the store knows about one entity.
#[derive(Debug, Clone, Default)]
struct Entry {
    /// Last good payload; `None` while unknown.
    payload: Option<String>,
    /// Consecutive failed reads.
    failures: u32,
    /// Whether the entity is published as available.
    online: bool,
    /// Whether the current denial has been logged.
    denied_logged: bool,
}

/// State and availability of every entity, plus gateway reachability.
#[derive(Debug, Clone)]
pub struct EntityStore {
    /// Per-entity state, excluding `reachability`.
    entries: BTreeMap<EntityKey, Entry>,
    /// Consecutive failures before an entity or the gateway counts as down.
    failure_threshold: u32,
    /// Consecutive reads where the gateway responded to no request.
    connection_failures: u32,
    /// Every available grid profile, once read.
    grid_profiles: Option<Vec<String>>,
}

impl EntityStore {
    /// Create a store with every entity unknown and offline.
    ///
    /// # Arguments
    ///
    /// * `keys` - Every entity, including `reachability`.
    /// * `failure_threshold` - Consecutive failures before going offline.
    ///
    /// # Returns
    ///
    /// An empty store.
    #[must_use = "constructing an `EntityStore` has no effect unless it is used"]
    pub fn new(keys: impl IntoIterator<Item = EntityKey>, failure_threshold: u32) -> Self {
        Self {
            entries: keys
                .into_iter()
                .filter(|key| *key != EntityKey::Site(SiteKey::Reachability))
                .map(|key| (key, Entry::default()))
                .collect(),
            failure_threshold,
            connection_failures: 0,
            grid_profiles: None,
        }
    }

    /// Fold one read into the store.
    ///
    /// Only the entities present in `readings` change. Reachability counts a
    /// failure when the gateway responded to no request, resets when it
    /// responded to any, and stays put when no request was made.
    ///
    /// # Arguments
    ///
    /// * `readings` - The result of reading some sources.
    ///
    /// # Returns
    ///
    /// `true` when the grid profile list changed.
    pub fn record(&mut self, readings: Readings) -> bool {
        match readings.responded {
            Some(true) => self.connection_failures = 0,
            Some(false) => {
                self.connection_failures = self.connection_failures.saturating_add(1);
            }
            None => {}
        }

        let threshold = self.failure_threshold;
        for (key, reading) in readings.values {
            let entry = self.entries.entry(key.clone()).or_default();
            match reading {
                Ok(payload) => {
                    entry.payload = payload;
                    entry.failures = 0;
                    entry.online = true;
                    entry.denied_logged = false;
                }
                Err(ReadError::Unreachable(_) | ReadError::Failed(_)) => {
                    entry.failures = entry.failures.saturating_add(1);
                    if entry.failures >= threshold {
                        entry.online = false;
                    }
                }
                Err(ReadError::Denied(reason)) => {
                    entry.online = false;
                    if !entry.denied_logged {
                        entry.denied_logged = true;
                        warn!(entity = %key.path(), %reason, "gateway denied access");
                    }
                }
                Err(ReadError::Unsupported) => {
                    entry.payload = None;
                    entry.online = false;
                }
            }
        }

        match readings.grid_profiles {
            Some(profiles) if self.grid_profiles.as_ref() != Some(&profiles) => {
                self.grid_profiles = Some(profiles);
                true
            }
            _ => false,
        }
    }

    /// Record the values a successful command wrote when the read-back failed.
    ///
    /// # Arguments
    ///
    /// * `values` - Each entity with the payload the command set.
    pub fn record_optimistic(&mut self, values: Vec<(EntityKey, String)>) {
        for (key, payload) in values {
            let entry = self.entries.entry(key).or_default();
            entry.payload = Some(payload);
            entry.failures = 0;
            entry.online = true;
            entry.denied_logged = false;
        }
    }

    /// Every available grid profile, once read.
    ///
    /// # Returns
    ///
    /// The profile names, or `None` before the list has been read.
    #[must_use = "returns the grid profile names without side effects"]
    pub fn grid_profiles(&self) -> Option<&[String]> {
        self.grid_profiles.as_deref()
    }

    /// Retained state, per-entity availability, reachability and options.
    ///
    /// # Arguments
    ///
    /// * `topics` - Topic layout.
    ///
    /// # Returns
    ///
    /// Every message, all retained.
    #[must_use = "returns the retained messages; it does not publish them"]
    pub fn messages(&self, topics: &Topics) -> Vec<PublishMessage> {
        let retained = |topic: String, payload: String| PublishMessage {
            topic,
            payload,
            retain: true,
        };
        let mut out = Vec::new();
        for (key, entry) in &self.entries {
            out.push(retained(
                topics.state(key),
                entry.payload.clone().unwrap_or_else(|| UNKNOWN.to_owned()),
            ));
            out.push(retained(
                topics.entity_availability(key),
                availability(entry.online).to_owned(),
            ));
        }

        let reachability = EntityKey::Site(SiteKey::Reachability);
        let reachable = self.connection_failures < self.failure_threshold;
        out.push(retained(
            topics.state(&reachability),
            if reachable { "ON" } else { "OFF" }.to_owned(),
        ));
        out.push(retained(
            topics.entity_availability(&reachability),
            availability(true).to_owned(),
        ));

        if let Some(profiles) = &self.grid_profiles
            && let Ok(json) = serde_json::to_string(profiles)
        {
            out.push(retained(topics.grid_profile_options(), json));
        }
        out
    }
}

/// Availability payload.
///
/// # Arguments
///
/// * `online` - Whether the entity is available.
///
/// # Returns
///
/// `online` or `offline`.
const fn availability(online: bool) -> &'static str {
    if online { "online" } else { "offline" }
}

#[cfg(test)]
mod tests {
    use enphase_api::Envoy;
    use pretty_assertions::assert_eq;
    use rstest::rstest;
    use wiremock::MockServer;

    use crate::entity::{EntityKey, SiteKey};
    use crate::read::{ALL_SOURCES, Gateway, ReadError, Readings, read};
    use crate::store::EntityStore;
    use crate::test_support::envoy_for;
    use crate::topics::Topics;

    /// One read of a single entity.
    enum Step {
        Ok(&'static str),
        Unknown,
        Unreachable,
        Failed,
        Denied,
        Unsupported,
    }

    /// Shorthand for a site entity key.
    ///
    /// # Arguments
    ///
    /// * `key` - The site entity.
    ///
    /// # Returns
    ///
    /// The entity key.
    fn site(key: SiteKey) -> EntityKey {
        EntityKey::Site(key)
    }

    /// A store of three site entities with a failure threshold of 3.
    ///
    /// # Returns
    ///
    /// The store.
    fn store() -> EntityStore {
        EntityStore::new(
            [
                site(SiteKey::ExportLimit),
                site(SiteKey::ProductionPower),
                site(SiteKey::Reachability),
            ],
            3,
        )
    }

    /// Readings holding one reading per item.
    ///
    /// # Arguments
    ///
    /// * `items` - Each entity and its read.
    ///
    /// # Returns
    ///
    /// The readings, with `responded` unset.
    fn readings(items: Vec<(SiteKey, Step)>) -> Readings {
        let mut out = Readings::default();
        for (key, step) in items {
            let reading = match step {
                Step::Ok(v) => Ok(Some(v.to_owned())),
                Step::Unknown => Ok(None),
                Step::Unreachable => Err(ReadError::Unreachable("down".into())),
                Step::Failed => Err(ReadError::Failed("boom".into())),
                Step::Denied => Err(ReadError::Denied("403".into())),
                Step::Unsupported => Err(ReadError::Unsupported),
            };
            out.values.insert(site(key), reading);
        }
        out
    }

    /// `(state payload, availability payload)` of a site entity.
    ///
    /// # Arguments
    ///
    /// * `store` - The store.
    /// * `key` - The site entity.
    ///
    /// # Returns
    ///
    /// Both payloads.
    ///
    /// # Panics
    ///
    /// Panics when the store publishes no message for the entity.
    fn view(store: &EntityStore, key: SiteKey) -> (String, String) {
        let topics = Topics::new("p");
        let entity = site(key);
        let messages = store.messages(&topics);
        let find = |topic: String| {
            messages
                .iter()
                .find(|m| m.topic == topic)
                .map(|m| m.payload.clone())
                .expect("message for the entity")
        };
        (
            find(topics.state(&entity)),
            find(topics.entity_availability(&entity)),
        )
    }

    #[rstest]
    #[case::ok_then_two_failures_stays_online(
        vec![Step::Ok("5"), Step::Unreachable, Step::Failed],
        ("5", "online"),
    )]
    #[case::three_failures_goes_offline_keeps_value(
        vec![Step::Ok("5"), Step::Unreachable, Step::Failed, Step::Unreachable],
        ("5", "offline"),
    )]
    #[case::denied_goes_offline_at_once(
        vec![Step::Ok("5"), Step::Denied],
        ("5", "offline"),
    )]
    #[case::unsupported_is_offline_unknown(
        vec![Step::Ok("5"), Step::Unsupported],
        ("None", "offline"),
    )]
    #[case::never_read_is_offline_none(vec![], ("None", "offline"))]
    #[case::unknown_value_is_online_none(vec![Step::Unknown], ("None", "online"))]
    #[case::denied_between_failures_still_counts_them(
        vec![Step::Failed, Step::Failed, Step::Denied, Step::Failed],
        ("None", "offline"),
    )]
    #[case::recovers_on_ok(
        vec![Step::Unreachable, Step::Unreachable, Step::Unreachable, Step::Ok("7")],
        ("7", "online"),
    )]
    fn availability_follows_readings(#[case] steps: Vec<Step>, #[case] expected: (&str, &str)) {
        let mut store = store();
        for step in steps {
            store.record(readings(vec![(SiteKey::ExportLimit, step)]));
        }
        assert_eq!(
            view(&store, SiteKey::ExportLimit),
            (expected.0.to_owned(), expected.1.to_owned())
        );
    }

    /// The `reachability` state payload.
    ///
    /// # Arguments
    ///
    /// * `store` - The store.
    ///
    /// # Returns
    ///
    /// `ON` or `OFF`.
    fn reachability(store: &EntityStore) -> String {
        view(store, SiteKey::Reachability).0
    }

    #[rstest]
    #[case::two_silent_reads_stay_on(vec![Some(false), Some(false)], "ON")]
    #[case::threshold_silent_reads_go_off(vec![Some(false), Some(false), Some(false)], "OFF")]
    #[case::a_response_resets(
        vec![Some(false), Some(false), Some(false), Some(true)],
        "ON",
    )]
    #[case::a_response_restarts_the_count(
        vec![Some(false), Some(false), Some(true), Some(false), Some(false)],
        "ON",
    )]
    #[case::no_request_leaves_it_alone(
        vec![Some(false), Some(false), Some(false), None],
        "OFF",
    )]
    fn reachability_follows_responses(
        #[case] responded: Vec<Option<bool>>,
        #[case] expected: &str,
    ) {
        let mut store = store();
        for outcome in responded {
            store.record(Readings {
                responded: outcome,
                ..Readings::default()
            });
        }
        assert_eq!(reachability(&store), expected);
    }

    /// A gateway with no net meter, a refused inverter list and `envoy`.
    ///
    /// # Arguments
    ///
    /// * `envoy` - Client for the gateway.
    ///
    /// # Returns
    ///
    /// The gateway.
    fn owner_gateway(envoy: Envoy) -> Gateway {
        Gateway {
            envoy,
            inverters: Vec::new(),
            inverter_list_denied: Some(ReadError::Denied("403".into())),
            production_switch: Err(ReadError::Denied("403".into())),
            net_meter: None,
        }
    }

    #[rstest]
    #[case::gateway_down(false, "OFF")]
    #[case::every_call_fails(true, "ON")]
    #[tokio::test]
    async fn full_reads_drive_reachability(#[case] answers: bool, #[case] expected: &str) {
        // An empty mock server answers 404 to every call.
        let server = MockServer::start().await;
        let envoy = if answers {
            envoy_for(&server)
        } else {
            Envoy::builder()
                .base_url("http://127.0.0.1:1".parse().expect("URL parses"))
                .build()
                .expect("test Envoy builds")
        };
        let gateway = owner_gateway(envoy);
        let mut store = store();

        for _ in 0_u32..3_u32 {
            store.record(Box::pin(read(&gateway, ALL_SOURCES)).await);
        }

        assert_eq!(reachability(&store), expected);
    }

    #[test]
    fn denied_does_not_affect_reachability() {
        let mut store = store();
        store.record(readings(vec![
            (SiteKey::ExportLimit, Step::Denied),
            (SiteKey::ProductionPower, Step::Ok("1")),
        ]));
        assert_eq!(
            view(&store, SiteKey::Reachability),
            ("ON".into(), "online".into())
        );
        assert_eq!(
            view(&store, SiteKey::ProductionPower),
            ("1".into(), "online".into())
        );
        assert_eq!(
            view(&store, SiteKey::ExportLimit),
            ("None".into(), "offline".into())
        );
    }

    #[test]
    fn partial_readings_keep_other_entities() {
        let mut store = store();
        store.record(readings(vec![(SiteKey::ProductionPower, Step::Ok("9"))]));
        store.record(readings(vec![(SiteKey::ExportLimit, Step::Ok("1"))]));
        assert_eq!(
            view(&store, SiteKey::ProductionPower),
            ("9".into(), "online".into())
        );
    }

    #[test]
    fn optimistic_value_replaces_state_and_goes_online() {
        let mut store = store();
        store.record(readings(vec![(SiteKey::ExportLimit, Step::Denied)]));
        store.record_optimistic(vec![(site(SiteKey::ExportLimit), "42".into())]);
        assert_eq!(
            view(&store, SiteKey::ExportLimit),
            ("42".into(), "online".into())
        );
    }

    #[test]
    fn record_reports_grid_profile_change() {
        let mut store = store();
        let topics = Topics::new("p");
        assert!(
            store
                .messages(&topics)
                .iter()
                .all(|m| m.topic != topics.grid_profile_options())
        );
        let profiles = || Readings {
            grid_profiles: Some(vec!["a".into(), "b".into()]),
            ..Readings::default()
        };
        assert!(store.record(profiles()));
        assert!(!store.record(profiles()));
        assert_eq!(
            store.grid_profiles(),
            Some(&["a".to_owned(), "b".to_owned()][..])
        );
        let options = store
            .messages(&topics)
            .into_iter()
            .find(|m| m.topic == topics.grid_profile_options())
            .expect("options message");
        assert_eq!(options.payload, r#"["a","b"]"#);
        assert!(options.retain);
    }
}

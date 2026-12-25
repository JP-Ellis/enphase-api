//! Command-line interface.

use std::path::PathBuf;

use crate::version::Version;

/// Parse and validate the export-limit cap: a finite, strictly positive wattage.
///
/// # Arguments
///
/// * `value` - The raw `--export-limit-max` argument.
///
/// # Returns
///
/// The parsed cap in watts.
///
/// # Errors
///
/// Returns a message if the value does not parse, is not finite (`nan`, `inf`),
/// or is not strictly positive — any of which would silently reject every
/// export-limit command or defeat the regulatory cap.
fn parse_export_limit_max(value: &str) -> Result<f64, String> {
    let watts: f64 = value
        .parse()
        .map_err(|_ignored| format!("`{value}` is not a number"))?;
    if watts.is_finite() && watts > 0.0 {
        Ok(watts)
    } else {
        Err(format!(
            "export-limit cap must be a finite, positive wattage, got `{value}`"
        ))
    }
}

/// The export-limit number's default maximum, in watts: the owner's regulatory
/// cap. Also the CLI default for `--export-limit-max`.
pub const DEFAULT_EXPORT_LIMIT_MAX: f64 = 5_000.0;

/// How the bridge presents its entities over MQTT.
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Mode {
    /// Publish Home Assistant MQTT discovery alongside the state topics.
    #[default]
    Ha,
    /// Publish only the state, command and availability topics.
    Generic,
}

/// How the bridge obtains its Envoy token.
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum TokenSource {
    /// Log in to Enlighten and request a token for the Envoy serial.
    #[default]
    Enlighten,
    /// Submit the Entrez token form; needs `--site-name`.
    EntrezForm,
    /// Use the static JWT given by `--token`; no account is needed.
    Token,
}

/// The `enphase-bridge` command-line arguments.
///
/// With no subcommand the bridge runs; the Enphase identity arguments are then
/// required (each may come from its environment variable) and validated at
/// startup. A subcommand such as `version` needs none of them.
#[derive(clap::Parser)]
#[command(name = "enphase-bridge")]
#[command(about = "Enphase ↔ MQTT bridge with optional Home Assistant discovery")]
#[command(version = Version::default())]
#[non_exhaustive]
pub struct Args {
    /// Increase verbosity level: `-v` info, `-vv` debug with timing.
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub verbosity: u8,

    /// Enphase account username, for token acquisition.
    #[arg(long, env = "ENPHASE_USERNAME")]
    pub username: Option<String>,

    /// Enphase account password, for token acquisition.
    #[arg(long, env = "ENPHASE_PASSWORD")]
    pub password: Option<String>,

    /// The Envoy JWT (`token` source only).
    #[arg(long, env = "ENPHASE_TOKEN")]
    pub token: Option<String>,

    /// Gateway host (IP or hostname).
    #[arg(long, env = "ENPHASE_GATEWAY_HOST")]
    pub host: Option<String>,

    /// How to obtain the Envoy token.
    #[arg(
        long,
        env = "ENPHASE_TOKEN_SOURCE",
        value_enum,
        default_value_t = TokenSource::Enlighten
    )]
    pub token_source: TokenSource,

    /// The site name the token is generated for (`entrez-form` only).
    #[arg(long, env = "ENPHASE_SITE_NAME")]
    pub site_name: Option<String>,

    /// The gateway serial the token is generated for; read from the gateway
    /// when unset.
    #[arg(long, env = "ENPHASE_GATEWAY_SERIAL")]
    pub serial_number: Option<String>,

    /// Whether the system is commissioned (`entrez-form` only; default `true`).
    #[arg(long, env = "ENPHASE_COMMISSIONED", action = clap::ArgAction::Set)]
    pub commissioned: Option<bool>,

    /// Optional path to a `0600` on-disk token cache.
    #[arg(long, env = "ENPHASE_TOKEN_CACHE")]
    pub token_cache: Option<PathBuf>,

    /// MQTT broker host.
    #[arg(long, env = "ENPHASE_MQTT_HOST", default_value = "localhost")]
    pub mqtt_host: String,

    /// MQTT broker port.
    #[arg(long, env = "ENPHASE_MQTT_PORT", default_value_t = 1883)]
    pub mqtt_port: u16,

    /// Optional MQTT username.
    #[arg(long, env = "ENPHASE_MQTT_USERNAME")]
    pub mqtt_username: Option<String>,

    /// Optional MQTT password.
    #[arg(long, env = "ENPHASE_MQTT_PASSWORD")]
    pub mqtt_password: Option<String>,

    /// MQTT client id.
    #[arg(long, env = "ENPHASE_MQTT_CLIENT_ID", default_value = "enphase-bridge")]
    pub mqtt_client_id: String,

    /// MQTT topic prefix for the bridge's command/state topics.
    #[arg(long, env = "ENPHASE_MQTT_TOPIC_PREFIX", default_value = "enphase")]
    pub topic_prefix: String,

    /// Whether to publish Home Assistant discovery (`ha`) or plain topics only
    /// (`generic`).
    #[arg(long, env = "ENPHASE_MQTT_MODE", value_enum, default_value_t = Mode::Ha)]
    pub mode: Mode,

    /// Home Assistant MQTT discovery prefix (`ha` mode only).
    #[arg(
        long,
        env = "ENPHASE_MQTT_DISCOVERY_PREFIX",
        default_value = "homeassistant"
    )]
    pub discovery_prefix: String,

    /// State poll interval, in seconds (must be at least 1).
    #[arg(
        long,
        env = "ENPHASE_BRIDGE_POLL_INTERVAL",
        default_value_t = 30,
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    pub poll_interval: u64,

    /// The export-limit number's maximum, in watts (the owner's regulatory cap).
    #[arg(
        long,
        env = "ENPHASE_BRIDGE_EXPORT_LIMIT_MAX",
        default_value_t = DEFAULT_EXPORT_LIMIT_MAX,
        value_parser = parse_export_limit_max
    )]
    pub export_limit_max: f64,

    /// Attempts to apply a command before reverting to last-known-good.
    #[arg(
        long,
        env = "ENPHASE_BRIDGE_COMMAND_RETRIES",
        default_value_t = 2,
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub command_retries: u32,

    /// Consecutive failed polls before an entity is marked unavailable.
    #[arg(
        long,
        env = "ENPHASE_BRIDGE_POLL_FAILURE_THRESHOLD",
        default_value_t = 3,
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub poll_failure_threshold: u32,

    /// Optional subcommand; absent means "run the bridge".
    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Args {
    /// Parse the process arguments and exit with a usage error if they are
    /// inconsistent.
    ///
    /// # Returns
    ///
    /// The validated arguments; exits the process on a usage error.
    #[inline]
    #[must_use = "dropping the result discards the parsed command line"]
    pub fn parse_validated() -> Self {
        Self::try_parse_validated_from(std::env::args_os()).unwrap_or_else(|err| err.exit())
    }

    /// Parse `args` and check the token-source constraints.
    ///
    /// Every source needs `--host`. `enlighten` needs `--username` and
    /// `--password`; `entrez-form` also needs `--site-name`; `token` needs
    /// `--token` only. `--site-name` and `--commissioned` are rejected outside
    /// `entrez-form`, and `--token` outside `token`. An empty value counts as
    /// absent, and the `version` subcommand skips these checks.
    ///
    /// # Arguments
    ///
    /// * `args` - The full argument list, program name first.
    ///
    /// # Returns
    ///
    /// The validated arguments.
    ///
    /// # Errors
    ///
    /// Returns a clap error if parsing fails or the combination is invalid.
    #[inline]
    pub fn try_parse_validated_from<I, T>(args: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        use clap::error::ErrorKind;
        use clap::{CommandFactory as _, Parser as _};

        let mut parsed = Self::try_parse_from(args)?;
        parsed.site_name = parsed.site_name.filter(|name| !name.is_empty());
        parsed.token = parsed.token.filter(|token| !token.is_empty());
        parsed.username = parsed.username.filter(|name| !name.is_empty());
        parsed.password = parsed.password.filter(|password| !password.is_empty());
        parsed.host = parsed.host.filter(|host| !host.is_empty());
        if matches!(parsed.command, Some(Command::Version)) {
            return Ok(parsed);
        }
        let account = parsed.username.is_some() && parsed.password.is_some();
        let problem = match parsed.token_source {
            _ if parsed.host.is_none() => Some("--host (ENPHASE_GATEWAY_HOST) is required"),
            TokenSource::Enlighten | TokenSource::EntrezForm if !account => Some(
                "--username and --password (ENPHASE_USERNAME, ENPHASE_PASSWORD) are required \
                 with --token-source enlighten or entrez-form",
            ),
            TokenSource::EntrezForm if parsed.site_name.is_none() => {
                Some("--token-source entrez-form requires --site-name (ENPHASE_SITE_NAME)")
            }
            TokenSource::Token if parsed.token.is_none() => {
                Some("--token-source token requires --token (ENPHASE_TOKEN)")
            }
            TokenSource::Enlighten | TokenSource::Token if parsed.site_name.is_some() => Some(
                "--site-name (ENPHASE_SITE_NAME) applies only with --token-source entrez-form; \
                 set ENPHASE_TOKEN_SOURCE=entrez-form (or --token-source entrez-form), \
                 or unset ENPHASE_SITE_NAME",
            ),
            TokenSource::Enlighten | TokenSource::Token if parsed.commissioned.is_some() => Some(
                "--commissioned (ENPHASE_COMMISSIONED) applies only with --token-source \
                 entrez-form; set ENPHASE_TOKEN_SOURCE=entrez-form (or --token-source \
                 entrez-form), or unset ENPHASE_COMMISSIONED",
            ),
            TokenSource::Enlighten | TokenSource::EntrezForm if parsed.token.is_some() => Some(
                "--token (ENPHASE_TOKEN) applies only with --token-source token; \
                 set ENPHASE_TOKEN_SOURCE=token (or --token-source token), \
                 or unset ENPHASE_TOKEN",
            ),
            TokenSource::Enlighten | TokenSource::EntrezForm | TokenSource::Token => None,
        };
        match problem {
            Some(message) => Err(Self::command().error(ErrorKind::ArgumentConflict, message)),
            None => Ok(parsed),
        }
    }
}

impl core::fmt::Debug for Args {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        /// Stand-in printed for a password that is set.
        const REDACTED: Option<&str> = Some("<redacted>");
        f.debug_struct("Args")
            .field("verbosity", &self.verbosity)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().and(REDACTED))
            .field("token", &self.token.as_ref().and(REDACTED))
            .field("host", &self.host)
            .field("token_source", &self.token_source)
            .field("site_name", &self.site_name)
            .field("serial_number", &self.serial_number)
            .field("commissioned", &self.commissioned)
            .field("token_cache", &self.token_cache)
            .field("mqtt_host", &self.mqtt_host)
            .field("mqtt_port", &self.mqtt_port)
            .field("mqtt_username", &self.mqtt_username)
            .field("mqtt_password", &self.mqtt_password.as_ref().and(REDACTED))
            .field("mqtt_client_id", &self.mqtt_client_id)
            .field("topic_prefix", &self.topic_prefix)
            .field("mode", &self.mode)
            .field("discovery_prefix", &self.discovery_prefix)
            .field("poll_interval", &self.poll_interval)
            .field("export_limit_max", &self.export_limit_max)
            .field("command_retries", &self.command_retries)
            .field("poll_failure_threshold", &self.poll_failure_threshold)
            .field("command", &self.command)
            .finish()
    }
}

/// The bridge's subcommands.
#[derive(clap::Subcommand, Debug)]
#[non_exhaustive]
pub enum Command {
    /// Print version information and exit.
    Version,
}

#[cfg(test)]
mod tests {
    use crate::cli::{Args, Mode, TokenSource};

    use clap::CommandFactory as _;
    use pretty_assertions::assert_eq;
    use rstest::rstest;

    #[rstest]
    #[case::enlighten_ok(&["--host", "h", "--username", "u", "--password", "p"], true)]
    #[case::enlighten_missing_password(&["--host", "h", "--username", "u"], false)]
    #[case::entrez_needs_site(
        &["--host", "h", "--username", "u", "--password", "p", "--token-source", "entrez-form"],
        false
    )]
    #[case::entrez_ok(
        &["--host", "h", "--username", "u", "--password", "p", "--token-source", "entrez-form",
          "--site-name", "s"],
        true
    )]
    #[case::entrez_uncommissioned(
        &["--host", "h", "--username", "u", "--password", "p", "--token-source", "entrez-form",
          "--site-name", "s", "--commissioned", "false"],
        true
    )]
    #[case::token_ok_without_account(
        &["--host", "h", "--token-source", "token", "--token", "jwt"],
        true
    )]
    #[case::token_source_needs_token(&["--host", "h", "--token-source", "token"], false)]
    #[case::token_without_token_source(
        &["--host", "h", "--username", "u", "--password", "p", "--token", "jwt"],
        false
    )]
    #[case::site_name_without_entrez(
        &["--host", "h", "--username", "u", "--password", "p", "--site-name", "s"],
        false
    )]
    #[case::commissioned_without_entrez(
        &["--host", "h", "--username", "u", "--password", "p", "--commissioned", "false"],
        false
    )]
    #[case::missing_host(&["--username", "u", "--password", "p"], false)]
    #[case::version_needs_nothing(&["version"], true)]
    #[case::generic_mode(
        &["--host", "h", "--username", "u", "--password", "p", "--mode", "generic"],
        true
    )]
    #[case::zero_poll_interval(
        &["--host", "h", "--username", "u", "--password", "p", "--poll-interval", "0"],
        false
    )]
    #[case::infinite_export_cap(
        &["--host", "h", "--username", "u", "--password", "p", "--export-limit-max", "inf"],
        false
    )]
    fn validates_arguments(#[case] args: &[&str], #[case] ok: bool) {
        let mut argv = vec!["enphase-bridge"];
        argv.extend_from_slice(args);
        assert_eq!(Args::try_parse_validated_from(argv).is_ok(), ok);
    }

    #[test]
    fn defaults_apply() {
        let args = Args::try_parse_validated_from([
            "enphase-bridge",
            "--host",
            "h",
            "--username",
            "u",
            "--password",
            "p",
        ])
        .expect("args parse");
        assert_eq!(args.mode, Mode::Ha);
        assert_eq!(args.token_source, TokenSource::Enlighten);
        assert_eq!(args.mqtt_host, "localhost");
        assert_eq!(args.mqtt_port, 1883);
        assert_eq!(args.mqtt_client_id, "enphase-bridge");
        assert_eq!(args.topic_prefix, "enphase");
        assert_eq!(args.discovery_prefix, "homeassistant");
        assert_eq!(args.poll_interval, 30);
        assert_eq!(args.command_retries, 2);
        assert_eq!(args.poll_failure_threshold, 3);
        assert!((args.export_limit_max - 5_000.0_f64).abs() < f64::EPSILON);
    }

    #[rstest]
    #[case::token("token", "ENPHASE_TOKEN")]
    #[case::mqtt_host("mqtt_host", "ENPHASE_MQTT_HOST")]
    #[case::mqtt_port("mqtt_port", "ENPHASE_MQTT_PORT")]
    #[case::mqtt_username("mqtt_username", "ENPHASE_MQTT_USERNAME")]
    #[case::mqtt_password("mqtt_password", "ENPHASE_MQTT_PASSWORD")]
    #[case::mqtt_client_id("mqtt_client_id", "ENPHASE_MQTT_CLIENT_ID")]
    #[case::topic_prefix("topic_prefix", "ENPHASE_MQTT_TOPIC_PREFIX")]
    #[case::mode("mode", "ENPHASE_MQTT_MODE")]
    #[case::discovery_prefix("discovery_prefix", "ENPHASE_MQTT_DISCOVERY_PREFIX")]
    #[case::poll_interval("poll_interval", "ENPHASE_BRIDGE_POLL_INTERVAL")]
    #[case::export_limit_max("export_limit_max", "ENPHASE_BRIDGE_EXPORT_LIMIT_MAX")]
    #[case::command_retries("command_retries", "ENPHASE_BRIDGE_COMMAND_RETRIES")]
    #[case::poll_failure_threshold(
        "poll_failure_threshold",
        "ENPHASE_BRIDGE_POLL_FAILURE_THRESHOLD"
    )]
    fn env_names_are_wired(#[case] id: &str, #[case] env: &str) {
        let command = Args::command();
        let arg = command
            .get_arguments()
            .find(|arg| arg.get_id() == id)
            .expect("argument exists");
        assert_eq!(arg.get_env().and_then(|name| name.to_str()), Some(env));
    }

    #[test]
    fn debug_redacts_passwords_and_token() {
        let args = Args::try_parse_validated_from([
            "enphase-bridge",
            "--host",
            "h",
            "--token-source",
            "token",
            "--token",
            "jwt-secret",
            "--mqtt-password",
            "swordfish",
        ])
        .expect("args parse");
        let debug = format!("{args:?}");
        assert!(
            !debug.contains("jwt-secret") && !debug.contains("swordfish"),
            "{debug}"
        );
    }
}

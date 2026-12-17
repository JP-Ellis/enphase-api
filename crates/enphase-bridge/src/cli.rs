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

/// How the bridge obtains its Envoy token.
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum TokenSource {
    /// Log in to Enlighten and request a token for the Envoy serial.
    #[default]
    Enlighten,
    /// Submit the Entrez token form; needs `--site-name`.
    EntrezForm,
}

/// The `enphase-bridge` command-line arguments.
///
/// With no subcommand the bridge runs; the Enphase identity arguments are then
/// required (each may come from its environment variable) and validated at
/// startup. A subcommand such as `version` needs none of them.
#[derive(clap::Parser)]
#[command(name = "enphase-bridge")]
#[command(about = "Enphase ↔ MQTT bridge for Home Assistant")]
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
    #[arg(long, env = "MQTT_BROKER_HOST", default_value = "localhost")]
    pub broker_host: String,

    /// MQTT broker port.
    #[arg(long, env = "MQTT_BROKER_PORT", default_value_t = 1883)]
    pub broker_port: u16,

    /// Optional MQTT username.
    #[arg(long, env = "MQTT_USERNAME")]
    pub mqtt_username: Option<String>,

    /// Optional MQTT password.
    #[arg(long, env = "MQTT_PASSWORD")]
    pub mqtt_password: Option<String>,

    /// MQTT client id.
    #[arg(long, env = "MQTT_CLIENT_ID", default_value = "enphase-bridge")]
    pub client_id: String,

    /// MQTT topic prefix for the bridge's command/state topics.
    #[arg(long, env = "MQTT_TOPIC_PREFIX", default_value = "enphase")]
    pub topic_prefix: String,

    /// State poll interval, in seconds (must be at least 1).
    #[arg(
        long,
        env = "POLL_INTERVAL",
        default_value_t = 30,
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    pub poll_interval: u64,

    /// The export-limit number's maximum, in watts (the owner's regulatory cap).
    #[arg(
        long,
        env = "EXPORT_LIMIT_MAX",
        default_value_t = crate::discovery::DEFAULT_EXPORT_LIMIT_MAX,
        value_parser = parse_export_limit_max
    )]
    pub export_limit_max: f64,

    /// Attempts to apply a command before reverting to last-known-good.
    #[arg(
        long,
        env = "COMMAND_RETRIES",
        default_value_t = 2,
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub command_retries: u32,

    /// Consecutive failed polls before an entity is marked unavailable.
    #[arg(
        long,
        env = "POLL_FAILURE_THRESHOLD",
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
    #[inline]
    #[must_use]
    pub fn parse_validated() -> Self {
        Self::try_parse_validated_from(std::env::args_os()).unwrap_or_else(|err| err.exit())
    }

    /// Parse `args` and check the token-source constraints.
    ///
    /// `--site-name` is required with `entrez-form`; `--site-name` and
    /// `--commissioned` are rejected with `enlighten`. An empty site name
    /// counts as absent, and the `version` subcommand skips these checks.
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
        if matches!(parsed.command, Some(Command::Version)) {
            return Ok(parsed);
        }
        let problem = match parsed.token_source {
            TokenSource::EntrezForm if parsed.site_name.is_none() => {
                Some("--token-source entrez-form requires --site-name (ENPHASE_SITE_NAME)")
            }
            TokenSource::Enlighten if parsed.site_name.is_some() => Some(
                "--site-name (ENPHASE_SITE_NAME) applies only with --token-source entrez-form; \
                 set ENPHASE_TOKEN_SOURCE=entrez-form (or --token-source entrez-form), \
                 or unset ENPHASE_SITE_NAME",
            ),
            TokenSource::Enlighten if parsed.commissioned.is_some() => Some(
                "--commissioned (ENPHASE_COMMISSIONED) applies only with --token-source \
                 entrez-form; set ENPHASE_TOKEN_SOURCE=entrez-form (or --token-source \
                 entrez-form), or unset ENPHASE_COMMISSIONED",
            ),
            TokenSource::Enlighten | TokenSource::EntrezForm => None,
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
            .field("host", &self.host)
            .field("token_source", &self.token_source)
            .field("site_name", &self.site_name)
            .field("serial_number", &self.serial_number)
            .field("commissioned", &self.commissioned)
            .field("token_cache", &self.token_cache)
            .field("broker_host", &self.broker_host)
            .field("broker_port", &self.broker_port)
            .field("mqtt_username", &self.mqtt_username)
            .field("mqtt_password", &self.mqtt_password.as_ref().and(REDACTED))
            .field("client_id", &self.client_id)
            .field("topic_prefix", &self.topic_prefix)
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
    use super::*;

    use clap::Parser as _;

    use pretty_assertions::assert_eq;
    use rstest::rstest;

    #[test]
    fn cli_parses_defaults() {
        let args = Args::try_parse_from([
            "enphase-bridge",
            "--username",
            "user",
            "--password",
            "pass",
            "--host",
            "envoy.local",
            "--serial-number",
            "121212121212",
        ])
        .expect("args parse");
        assert!(args.command.is_none());
        assert_eq!(args.poll_interval, 30);
        assert_eq!(args.topic_prefix, "enphase");
    }

    #[test]
    fn cli_parses_resilience_knobs() {
        let args = Args::try_parse_from([
            "enphase-bridge",
            "--username",
            "user",
            "--password",
            "pass",
            "--host",
            "envoy.local",
            "--serial-number",
            "121212121212",
        ])
        .expect("args parse");
        assert!((args.export_limit_max - 5_000.0_f64).abs() < f64::EPSILON);
        assert_eq!(args.command_retries, 2);
        assert_eq!(args.poll_failure_threshold, 3);
    }

    #[test]
    fn export_limit_max_rejects_non_finite_and_non_positive() {
        for bad in ["nan", "inf", "-1", "0"] {
            let result = Args::try_parse_from([
                "enphase-bridge",
                "--username",
                "user",
                "--password",
                "pass",
                "--host",
                "envoy.local",
                "--serial-number",
                "121212121212",
                "--export-limit-max",
                bad,
            ]);
            let _err = result.expect_err("non-finite or non-positive cap is rejected");
        }
    }

    #[test]
    fn export_limit_max_accepts_a_positive_cap() {
        let args = Args::try_parse_from([
            "enphase-bridge",
            "--username",
            "user",
            "--password",
            "pass",
            "--host",
            "envoy.local",
            "--serial-number",
            "121212121212",
            "--export-limit-max",
            "3000",
        ])
        .expect("args parse");
        assert!((args.export_limit_max - 3_000.0_f64).abs() < f64::EPSILON);
    }

    #[test]
    fn poll_failure_threshold_rejects_zero() {
        let result = Args::try_parse_from([
            "enphase-bridge",
            "--username",
            "user",
            "--password",
            "pass",
            "--host",
            "envoy.local",
            "--serial-number",
            "121212121212",
            "--poll-failure-threshold",
            "0",
        ]);
        let _err = result.expect_err("zero threshold is rejected");
    }

    #[test]
    fn commissioned_flag_accepts_false_with_entrez_form() {
        let args = Args::try_parse_validated_from([
            "enphase-bridge",
            "--token-source",
            "entrez-form",
            "--site-name",
            "Site",
            "--commissioned",
            "false",
        ])
        .expect("args parse");
        assert_eq!(args.commissioned, Some(false));
    }

    #[rstest]
    #[case::enlighten_minimal(&[], true)]
    #[case::enlighten_explicit(&["--token-source", "enlighten"], true)]
    #[case::entrez_form_with_site_name(
        &["--token-source", "entrez-form", "--site-name", "Site"],
        true
    )]
    #[case::entrez_form_uncommissioned(
        &["--token-source", "entrez-form", "--site-name", "Site", "--commissioned", "false"],
        true
    )]
    #[case::entrez_form_without_site_name(&["--token-source", "entrez-form"], false)]
    #[case::enlighten_with_site_name(&["--site-name", "Site"], false)]
    #[case::enlighten_with_commissioned(&["--commissioned", "false"], false)]
    #[case::enlighten_with_empty_site_name(&["--site-name", ""], true)]
    #[case::version_ignores_site_name(&["--site-name", "Site", "version"], true)]
    #[case::version_ignores_commissioned(&["--commissioned", "true", "version"], true)]
    fn token_source_args(#[case] extra: &[&str], #[case] valid: bool) {
        let mut argv = vec!["enphase-bridge"];
        argv.extend_from_slice(extra);
        assert_eq!(Args::try_parse_validated_from(argv).is_ok(), valid);
    }

    #[rstest]
    #[case::site_name(&["--site-name", "Site"], "unset ENPHASE_SITE_NAME")]
    #[case::commissioned(&["--commissioned", "false"], "unset ENPHASE_COMMISSIONED")]
    fn enlighten_conflict_names_the_fix(#[case] extra: &[&str], #[case] unset: &str) {
        let mut argv = vec!["enphase-bridge"];
        argv.extend_from_slice(extra);
        let message = Args::try_parse_validated_from(argv)
            .expect_err("conflict is rejected")
            .to_string();
        assert!(
            message.contains("ENPHASE_TOKEN_SOURCE=entrez-form") && message.contains(unset),
            "{message}"
        );
    }

    #[test]
    fn debug_redacts_passwords() {
        let args = Args::try_parse_from([
            "enphase-bridge",
            "--password",
            "hunter2",
            "--mqtt-password",
            "swordfish",
        ])
        .expect("args parse");
        let debug = format!("{args:?}");
        assert!(
            !debug.contains("hunter2") && !debug.contains("swordfish"),
            "{debug}"
        );
    }

    #[test]
    fn token_source_defaults_to_enlighten() {
        let args = Args::try_parse_validated_from(["enphase-bridge"]).expect("args parse");
        assert_eq!(args.token_source, TokenSource::Enlighten);
    }
}

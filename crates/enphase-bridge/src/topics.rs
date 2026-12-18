//! MQTT topic layout for the bridge.
//!
//! Every topic is derived from a single configurable prefix, so the whole
//! namespace moves together when the prefix changes.

use crate::entity::EntityKey;

/// The set of MQTT topics the bridge publishes to and subscribes from.
///
/// Each field is `format!("{prefix}/<suffix>")` for a fixed suffix, built once
/// in [`BridgeTopics::new`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct BridgeTopics {
    /// Availability topic carrying `online`/`offline` (also the Last Will).
    pub availability: String,
    /// State topic for the panels switch.
    pub panels_state: String,
    /// Command topic for the panels switch.
    pub panels_command: String,
    /// State topic for the export-limit number.
    pub export_limit_state: String,
    /// Command topic for the export-limit number.
    pub export_limit_command: String,
    /// State topic for the grid-profile select.
    pub grid_profile_state: String,
    /// Command topic for the grid-profile select.
    pub grid_profile_command: String,
    /// Per-entity availability topic for the panels switch.
    pub panels_availability: String,
    /// Per-entity availability topic for the export-limit number.
    pub export_limit_availability: String,
    /// Per-entity availability topic for the grid-profile select.
    pub grid_profile_availability: String,
    /// State topic for the connection-level reachability sensor.
    pub reachability_state: String,
}

impl BridgeTopics {
    /// Build the topic set for a given prefix.
    ///
    /// # Arguments
    ///
    /// * `prefix` - The MQTT topic prefix all bridge topics hang off.
    ///
    /// # Returns
    ///
    /// A [`BridgeTopics`] with every topic string precomputed.
    #[inline]
    #[must_use]
    pub fn new(prefix: &str) -> Self {
        Self {
            availability: format!("{prefix}/availability"),
            panels_state: format!("{prefix}/panels/state"),
            panels_command: format!("{prefix}/panels/command"),
            export_limit_state: format!("{prefix}/export_limit/state"),
            export_limit_command: format!("{prefix}/export_limit/command"),
            grid_profile_state: format!("{prefix}/grid_profile/state"),
            grid_profile_command: format!("{prefix}/grid_profile/command"),
            panels_availability: format!("{prefix}/panels/availability"),
            export_limit_availability: format!("{prefix}/export_limit/availability"),
            grid_profile_availability: format!("{prefix}/grid_profile/availability"),
            reachability_state: format!("{prefix}/reachability/state"),
        }
    }
}

/// The topic tree below one prefix, keyed by [`EntityKey`].
#[derive(Debug, Clone)]
pub struct Topics {
    /// The prefix every topic hangs off.
    prefix: String,
}

impl Topics {
    /// Build the topic tree for a prefix.
    ///
    /// # Arguments
    ///
    /// * `prefix` - The MQTT topic prefix.
    ///
    /// # Returns
    ///
    /// A [`Topics`] rooted at `prefix`.
    #[must_use]
    pub fn new(prefix: &str) -> Self {
        Self {
            prefix: prefix.to_owned(),
        }
    }

    /// Bridge availability topic (also the Last Will).
    ///
    /// # Returns
    ///
    /// `<prefix>/availability`.
    #[must_use]
    pub fn availability(&self) -> String {
        format!("{}/availability", self.prefix)
    }

    /// State topic of an entity.
    ///
    /// # Arguments
    ///
    /// * `key` - The entity.
    ///
    /// # Returns
    ///
    /// `<prefix>/<path>`.
    #[must_use]
    pub fn state(&self, key: &EntityKey) -> String {
        format!("{}/{}", self.prefix, key.path())
    }

    /// Command topic of an entity.
    ///
    /// # Arguments
    ///
    /// * `key` - The entity.
    ///
    /// # Returns
    ///
    /// `<prefix>/<path>/set`.
    #[must_use]
    pub fn command(&self, key: &EntityKey) -> String {
        format!("{}/{}/set", self.prefix, key.path())
    }

    /// Per-entity availability topic.
    ///
    /// # Arguments
    ///
    /// * `key` - The entity.
    ///
    /// # Returns
    ///
    /// `<prefix>/<path>/availability`.
    #[must_use]
    pub fn entity_availability(&self, key: &EntityKey) -> String {
        format!("{}/{}/availability", self.prefix, key.path())
    }

    /// Topic carrying the grid profile options.
    ///
    /// # Returns
    ///
    /// `<prefix>/grid_profile/options`.
    #[must_use]
    pub fn grid_profile_options(&self) -> String {
        format!("{}/grid_profile/options", self.prefix)
    }

    /// Topic carrying the bridge info object.
    ///
    /// # Returns
    ///
    /// `<prefix>/info`.
    #[must_use]
    pub fn info(&self) -> String {
        format!("{}/info", self.prefix)
    }

    /// Subscription filter covering every command topic.
    ///
    /// Topics that do not end in `/set` are ignored by [`Topics::parse_command`].
    ///
    /// # Returns
    ///
    /// `<prefix>/#`.
    #[must_use]
    pub fn command_filter(&self) -> String {
        format!("{}/#", self.prefix)
    }

    /// The control a topic commands.
    ///
    /// # Arguments
    ///
    /// * `topic` - A received topic.
    ///
    /// # Returns
    ///
    /// The control, or `None` for anything that is not
    /// `<prefix>/<control path>/set`.
    #[must_use]
    pub fn parse_command(&self, topic: &str) -> Option<EntityKey> {
        let path = topic
            .strip_prefix(self.prefix.as_str())?
            .strip_prefix('/')?
            .strip_suffix("/set")?;
        EntityKey::from_path(path).filter(EntityKey::is_control)
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use rstest::rstest;

    use crate::entity::{EntityKey, InverterKey, SiteKey};
    use crate::topics::{BridgeTopics, Topics};

    #[test]
    fn topics_use_prefix() {
        let topics = BridgeTopics::new("enphase");
        assert_eq!(topics.panels_command, "enphase/panels/command");
        assert_eq!(topics.availability, "enphase/availability");
        assert_eq!(topics.export_limit_state, "enphase/export_limit/state");
        assert_eq!(topics.grid_profile_command, "enphase/grid_profile/command");
        assert_eq!(topics.panels_availability, "enphase/panels/availability");
        assert_eq!(
            topics.export_limit_availability,
            "enphase/export_limit/availability"
        );
        assert_eq!(
            topics.grid_profile_availability,
            "enphase/grid_profile/availability"
        );
        assert_eq!(topics.reachability_state, "enphase/reachability/state");
    }

    #[rstest]
    #[case::site_control("enphase/panels/set", Some(EntityKey::Site(SiteKey::Panels)))]
    #[case::inverter_power(
        "enphase/inverter/482212345678/power/set",
        Some(EntityKey::Inverter { serial: "482212345678".into(), key: InverterKey::Power })
    )]
    #[case::sensor("enphase/production_power/set", None)]
    #[case::not_a_command("enphase/panels", None)]
    #[case::other_prefix("other/panels/set", None)]
    #[case::inverter_output("enphase/inverter/482212345678/output/set", None)]
    fn parse_command_accepts_only_control_set_topics(
        #[case] topic: &str,
        #[case] expected: Option<EntityKey>,
    ) {
        assert_eq!(Topics::new("enphase").parse_command(topic), expected);
    }

    #[test]
    fn topics_follow_the_tree() {
        let topics = Topics::new("enphase");
        let key = EntityKey::Site(SiteKey::ExportLimit);
        assert_eq!(topics.state(&key), "enphase/export_limit");
        assert_eq!(topics.command(&key), "enphase/export_limit/set");
        assert_eq!(
            topics.entity_availability(&key),
            "enphase/export_limit/availability"
        );
        assert_eq!(topics.availability(), "enphase/availability");
        assert_eq!(
            topics.grid_profile_options(),
            "enphase/grid_profile/options"
        );
        assert_eq!(topics.info(), "enphase/info");
        assert_eq!(topics.command_filter(), "enphase/#");
    }
}

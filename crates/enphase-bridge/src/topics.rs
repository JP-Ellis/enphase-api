//! MQTT topic layout for the bridge.
//!
//! Every topic is derived from a single configurable prefix, so the whole
//! namespace moves together when the prefix changes.

use crate::entity::EntityKey;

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
    #[must_use = "constructing a `Topics` has no effect unless it is used"]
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
    #[must_use = "returns the bridge availability topic without side effects"]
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
    #[must_use = "returns the state topic without side effects"]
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
    #[must_use = "returns the command topic without side effects"]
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
    #[must_use = "returns the entity availability topic without side effects"]
    pub fn entity_availability(&self, key: &EntityKey) -> String {
        format!("{}/{}/availability", self.prefix, key.path())
    }

    /// Topic carrying the grid profile options.
    ///
    /// # Returns
    ///
    /// `<prefix>/grid_profile/options`.
    #[must_use = "returns the grid profile options topic without side effects"]
    pub fn grid_profile_options(&self) -> String {
        format!("{}/grid_profile/options", self.prefix)
    }

    /// Topic carrying the bridge info object.
    ///
    /// # Returns
    ///
    /// `<prefix>/info`.
    #[must_use = "returns the bridge info topic without side effects"]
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
    #[must_use = "returns the subscription filter; it does not subscribe"]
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
    #[must_use = "returns the commanded entity; the command is not applied"]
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
    use crate::topics::Topics;

    #[rstest]
    #[case::site_control("enphase/production/set", Some(EntityKey::Site(SiteKey::Production)))]
    #[case::inverter_power(
        "enphase/inverter/482212345678/power/set",
        Some(EntityKey::Inverter { serial: "482212345678".into(), key: InverterKey::Power })
    )]
    #[case::sensor("enphase/production_power/set", None)]
    #[case::not_a_command("enphase/production", None)]
    #[case::other_prefix("other/production/set", None)]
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

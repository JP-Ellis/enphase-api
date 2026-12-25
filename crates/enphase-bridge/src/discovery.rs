//! Home Assistant MQTT discovery configuration builders.
//!
//! [`discovery_messages`] derives one retained config per entity from the
//! entity table, the topic tree and the gateway's identity.

use serde_json::json;

use crate::entity::{DeviceRef, EntitySpec, Kind};
use crate::read::GatewayInfo;
use crate::store::PublishMessage;
use crate::topics::Topics;

/// The device block for an entity's owning device.
///
/// # Arguments
///
/// * `device` - The device the entity belongs to.
/// * `gateway` - The gateway's identity.
///
/// # Returns
///
/// The Home Assistant `device` JSON object.
fn device_for(device: &DeviceRef, gateway: &GatewayInfo) -> serde_json::Value {
    match *device {
        DeviceRef::Gateway => {
            let mut block = json!({
                "identifiers": [format!("enphase_{}", gateway.serial)],
                "name": "Enphase Gateway",
                "manufacturer": "Enphase",
                "model": "IQ Gateway",
                "serial_number": gateway.serial,
                "sw_version": gateway.firmware,
            });
            if let (Some(part), Some(map)) = (&gateway.part_number, block.as_object_mut()) {
                map.insert("model_id".to_owned(), json!(part));
            }
            block
        }
        DeviceRef::Inverter(ref serial) => json!({
            "identifiers": [format!("enphase_inverter_{serial}")],
            "name": format!("Microinverter {serial}"),
            "manufacturer": "Enphase",
            "model": "Microinverter",
            "serial_number": serial,
            "via_device": format!("enphase_{}", gateway.serial),
        }),
    }
}

/// Build the retained discovery message for every entity.
///
/// The `grid_profile` select is omitted while `grid_profiles` is empty, since
/// Home Assistant rejects a select without options.
///
/// # Arguments
///
/// * `specs` - The entity table.
/// * `topics` - The topic tree.
/// * `discovery_prefix` - Home Assistant's discovery prefix.
/// * `gateway` - The gateway's identity.
/// * `grid_profiles` - Grid profile names offered by the select.
///
/// # Returns
///
/// One retained config message per entity.
#[must_use = "returns the discovery messages; it does not publish them"]
#[expect(
    clippy::rest_pattern_accessible_field,
    reason = "only the variant picks the component"
)]
pub fn discovery_messages(
    specs: &[EntitySpec],
    topics: &Topics,
    discovery_prefix: &str,
    gateway: &GatewayInfo,
    grid_profiles: &[String],
) -> Vec<PublishMessage> {
    specs
        .iter()
        .filter(|spec| !(matches!(spec.kind, Kind::Select) && grid_profiles.is_empty()))
        .map(|spec| {
            let path = spec.key.path();
            let object_id = path.replace('/', "_");
            let component = match spec.kind {
                Kind::Switch => "switch",
                Kind::Number { .. } => "number",
                Kind::Select => "select",
                Kind::Sensor { .. } => "sensor",
                Kind::Connectivity => "binary_sensor",
            };
            let mut availability = vec![json!({ "topic": topics.availability() })];
            if !matches!(spec.kind, Kind::Connectivity) {
                availability.push(json!({ "topic": topics.entity_availability(&spec.key) }));
            }
            let mut payload = json!({
                "name": spec.name,
                "unique_id": format!("enphase_{}_{object_id}", gateway.serial),
                "state_topic": topics.state(&spec.key),
                "availability": availability,
                "availability_mode": "all",
                "device": device_for(&spec.device, gateway),
            });
            let mut extra = match spec.kind {
                Kind::Switch => json!({ "payload_on": "ON", "payload_off": "OFF" }),
                Kind::Number {
                    min,
                    max,
                    step,
                    unit,
                } => json!({
                    "min": min,
                    "max": max,
                    "step": step,
                    "unit_of_measurement": unit,
                    "mode": "box",
                }),
                Kind::Select => json!({ "options": grid_profiles }),
                Kind::Sensor {
                    unit,
                    device_class,
                    state_class,
                } => json!({
                    "unit_of_measurement": unit,
                    "device_class": device_class,
                    "state_class": state_class,
                }),
                Kind::Connectivity => json!({
                    "payload_on": "ON",
                    "payload_off": "OFF",
                    "device_class": "connectivity",
                    "entity_category": "diagnostic",
                }),
            };
            if let (Some(base), Some(add)) = (payload.as_object_mut(), extra.as_object_mut()) {
                base.append(add);
                if spec.key.is_control() {
                    base.insert("command_topic".to_owned(), json!(topics.command(&spec.key)));
                }
            }
            PublishMessage {
                topic: format!(
                    "{discovery_prefix}/{component}/enphase_{}/{object_id}/config",
                    gateway.serial
                ),
                payload: payload.to_string(),
                retain: true,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use crate::discovery::discovery_messages;
    use crate::entity::EntitySpec;
    use crate::read::GatewayInfo;
    use crate::store::PublishMessage;
    use crate::topics::Topics;

    /// The fixture gateway's identity.
    ///
    /// # Returns
    ///
    /// Its serial, firmware and part number.
    fn gateway() -> GatewayInfo {
        GatewayInfo {
            serial: "121212121212".to_owned(),
            firmware: "D8.3.5528".to_owned(),
            part_number: Some("800-00654-r08".to_owned()),
        }
    }

    /// The fixture gateway's grid profiles.
    ///
    /// # Returns
    ///
    /// Two profile ids.
    fn profiles() -> Vec<String> {
        vec!["AUS_A:1.2".to_owned(), "AUS_B:1.2".to_owned()]
    }

    /// Discovery for a gateway with one microinverter.
    ///
    /// # Arguments
    ///
    /// * `profiles` - Grid profiles to offer.
    ///
    /// # Returns
    ///
    /// The entity table and its discovery messages.
    fn all_messages(profiles: &[String]) -> (Vec<EntitySpec>, Vec<PublishMessage>) {
        let specs = crate::entity::entities(&["482212345678".to_owned()], 5000.0);
        let msgs = discovery_messages(
            &specs,
            &Topics::new("enphase"),
            "homeassistant",
            &gateway(),
            profiles,
        );
        (specs, msgs)
    }

    #[test]
    fn discovery_matches_snapshot() {
        let (_, msgs) = all_messages(&profiles());
        let view: Vec<(String, serde_json::Value)> = msgs
            .into_iter()
            .map(|m| {
                let v = serde_json::from_str(&m.payload).expect("payload is JSON");
                (m.topic, v)
            })
            .collect();
        insta::assert_json_snapshot!(view);
    }

    #[test]
    fn every_entity_has_one_config() {
        let (specs, msgs) = all_messages(&profiles());
        let unique: std::collections::HashSet<&str> =
            msgs.iter().map(|m| m.topic.as_str()).collect();
        assert_eq!(msgs.len(), specs.len());
        assert_eq!(unique.len(), specs.len());
        assert!(msgs.iter().all(|m| m.retain));
    }

    #[test]
    fn empty_profiles_omit_the_select() {
        let (specs, msgs) = all_messages(&[]);
        assert_eq!(msgs.len(), specs.len() - 1);
        assert!(msgs.iter().all(|m| !m.topic.contains("/select/")));
    }
}

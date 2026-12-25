//! The table of every entity the bridge exposes.
//!
//! One [`EntityKey`] identifies an entity across state, command and discovery
//! topics. [`entities`] lists every entity for a gateway so the poller, the
//! command dispatcher and Home Assistant discovery all read the same rows.

/// A site-level entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SiteKey {
    /// System-wide production switch.
    Production,
    /// Whether the export limit is enforced.
    ExportLimitEnabled,
    /// Export limit in watts.
    ExportLimit,
    /// Whether the PV limit is enforced.
    PvLimitEnabled,
    /// PV limit in percent.
    PvLimit,
    /// Active grid profile.
    GridProfile,
    /// Production power.
    ProductionPower,
    /// Consumption power.
    ConsumptionPower,
    /// Grid power.
    GridPower,
    /// Lifetime production energy.
    ProductionEnergy,
    /// Lifetime consumption energy.
    ConsumptionEnergy,
    /// Lifetime grid import energy.
    GridImportEnergy,
    /// Lifetime grid export energy.
    GridExportEnergy,
    /// Whether the gateway answers.
    Reachability,
}

impl SiteKey {
    /// Every site key in table order.
    const ALL: [Self; 14] = [
        Self::Production,
        Self::ExportLimitEnabled,
        Self::ExportLimit,
        Self::PvLimitEnabled,
        Self::PvLimit,
        Self::GridProfile,
        Self::ProductionPower,
        Self::ConsumptionPower,
        Self::GridPower,
        Self::ProductionEnergy,
        Self::ConsumptionEnergy,
        Self::GridImportEnergy,
        Self::GridExportEnergy,
        Self::Reachability,
    ];

    /// The `snake_case` topic segment.
    ///
    /// # Returns
    ///
    /// The path segment for this key.
    const fn segment(self) -> &'static str {
        match self {
            Self::Production => "production",
            Self::ExportLimitEnabled => "export_limit_enabled",
            Self::ExportLimit => "export_limit",
            Self::PvLimitEnabled => "pv_limit_enabled",
            Self::PvLimit => "pv_limit",
            Self::GridProfile => "grid_profile",
            Self::ProductionPower => "production_power",
            Self::ConsumptionPower => "consumption_power",
            Self::GridPower => "grid_power",
            Self::ProductionEnergy => "production_energy",
            Self::ConsumptionEnergy => "consumption_energy",
            Self::GridImportEnergy => "grid_import_energy",
            Self::GridExportEnergy => "grid_export_energy",
            Self::Reachability => "reachability",
        }
    }

    /// The human-readable entity name.
    ///
    /// # Returns
    ///
    /// The display name for this key.
    const fn name(self) -> &'static str {
        match self {
            Self::Production => "Production",
            Self::ExportLimitEnabled => "Export limit enabled",
            Self::ExportLimit => "Export limit",
            Self::PvLimitEnabled => "PV limit enabled",
            Self::PvLimit => "PV limit",
            Self::GridProfile => "Grid profile",
            Self::ProductionPower => "Production power",
            Self::ConsumptionPower => "Consumption power",
            Self::GridPower => "Grid power",
            Self::ProductionEnergy => "Production energy",
            Self::ConsumptionEnergy => "Consumption energy",
            Self::GridImportEnergy => "Grid import energy",
            Self::GridExportEnergy => "Grid export energy",
            Self::Reachability => "Reachability",
        }
    }
}

/// A per-microinverter entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InverterKey {
    /// Inverter on/off switch.
    Power,
    /// Inverter output power.
    Output,
}

/// Identifies one entity.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntityKey {
    /// A site-level entity.
    Site(SiteKey),
    /// A per-microinverter entity.
    Inverter {
        /// Microinverter serial number.
        serial: String,
        /// Which of the inverter's entities.
        key: InverterKey,
    },
}

impl EntityKey {
    /// Topic path below the prefix.
    ///
    /// # Returns
    ///
    /// For example `production` or `inverter/<serial>/power`.
    #[must_use = "returns the topic path without side effects"]
    pub fn path(&self) -> String {
        match *self {
            Self::Site(site) => site.segment().to_owned(),
            Self::Inverter { ref serial, key } => {
                let leaf = match key {
                    InverterKey::Power => "power",
                    InverterKey::Output => "output",
                };
                format!("inverter/{serial}/{leaf}")
            }
        }
    }

    /// Inverse of [`EntityKey::path`].
    ///
    /// # Arguments
    ///
    /// * `path` - A topic path below the prefix.
    ///
    /// # Returns
    ///
    /// The key, or `None` when `path` matches no entity exactly.
    #[must_use = "returns the parsed key, or `None` if no entity matches"]
    pub fn from_path(path: &str) -> Option<Self> {
        if let Some(rest) = path.strip_prefix("inverter/") {
            let (serial, leaf) = rest.split_once('/')?;
            if serial.is_empty() || serial.contains(['/', '+', '#']) {
                return None;
            }
            let key = match leaf {
                "power" => InverterKey::Power,
                "output" => InverterKey::Output,
                _ => return None,
            };
            return Some(Self::Inverter {
                serial: serial.to_owned(),
                key,
            });
        }
        SiteKey::ALL
            .into_iter()
            .find(|site| site.segment() == path)
            .map(Self::Site)
    }

    /// Whether the entity accepts commands.
    ///
    /// # Returns
    ///
    /// `true` for switches, numbers and the select.
    #[must_use = "only reports whether the entity accepts commands"]
    #[expect(
        clippy::rest_pattern_accessible_field,
        reason = "the serial plays no part"
    )]
    pub const fn is_control(&self) -> bool {
        match *self {
            Self::Site(site) => matches!(
                site,
                SiteKey::Production
                    | SiteKey::ExportLimitEnabled
                    | SiteKey::ExportLimit
                    | SiteKey::PvLimitEnabled
                    | SiteKey::PvLimit
                    | SiteKey::GridProfile
            ),
            Self::Inverter { key, .. } => matches!(key, InverterKey::Power),
        }
    }
}

/// The Home Assistant entity type and its parameters.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// On/off switch.
    Switch,
    /// Numeric input.
    Number {
        /// Lowest accepted value.
        min: f64,
        /// Highest accepted value.
        max: f64,
        /// Increment.
        step: f64,
        /// Unit of measurement.
        unit: &'static str,
    },
    /// Option picker.
    Select,
    /// Read-only measurement.
    Sensor {
        /// Unit of measurement.
        unit: &'static str,
        /// Home Assistant device class.
        device_class: &'static str,
        /// Home Assistant state class.
        state_class: &'static str,
    },
    /// Connectivity binary sensor.
    Connectivity,
}

/// The Home Assistant device an entity belongs to.
#[derive(Debug, Clone, PartialEq)]
pub enum DeviceRef {
    /// The gateway itself.
    Gateway,
    /// A microinverter, by serial number.
    Inverter(String),
}

/// One row of the entity table.
#[derive(Debug, Clone, PartialEq)]
pub struct EntitySpec {
    /// Entity identity.
    pub key: EntityKey,
    /// Display name.
    pub name: &'static str,
    /// Entity type.
    pub kind: Kind,
    /// Owning device.
    pub device: DeviceRef,
}

/// A power sensor kind.
const POWER: Kind = Kind::Sensor {
    unit: "W",
    device_class: "power",
    state_class: "measurement",
};

/// An energy sensor kind.
const ENERGY: Kind = Kind::Sensor {
    unit: "Wh",
    device_class: "energy",
    state_class: "total_increasing",
};

/// The entity kind of a site key.
///
/// # Arguments
///
/// * `site` - The site key.
/// * `export_limit_max` - Upper bound of the export-limit number, in watts.
///
/// # Returns
///
/// The kind for that key.
fn site_kind(site: SiteKey, export_limit_max: f64) -> Kind {
    match site {
        SiteKey::Production | SiteKey::ExportLimitEnabled | SiteKey::PvLimitEnabled => Kind::Switch,
        SiteKey::ExportLimit => Kind::Number {
            min: 0.0,
            max: export_limit_max,
            step: 1.0,
            unit: "W",
        },
        SiteKey::PvLimit => Kind::Number {
            min: 0.0,
            max: 100.0,
            step: 1.0,
            unit: "%",
        },
        SiteKey::GridProfile => Kind::Select,
        SiteKey::ProductionPower | SiteKey::ConsumptionPower | SiteKey::GridPower => POWER,
        SiteKey::ProductionEnergy
        | SiteKey::ConsumptionEnergy
        | SiteKey::GridImportEnergy
        | SiteKey::GridExportEnergy => ENERGY,
        SiteKey::Reachability => Kind::Connectivity,
    }
}

/// Every entity for this gateway.
///
/// # Arguments
///
/// * `inverter_serials` - Serial numbers of the microinverters.
/// * `export_limit_max` - Upper bound of the export-limit number, in watts.
///
/// # Returns
///
/// Site rows in [`SiteKey`] order, then Power and Output per serial.
#[must_use = "returns the entity table; nothing is registered or published"]
pub fn entities(inverter_serials: &[String], export_limit_max: f64) -> Vec<EntitySpec> {
    let mut specs: Vec<EntitySpec> = SiteKey::ALL
        .into_iter()
        .map(|site| EntitySpec {
            key: EntityKey::Site(site),
            name: site.name(),
            kind: site_kind(site, export_limit_max),
            device: DeviceRef::Gateway,
        })
        .collect();
    for serial in inverter_serials {
        for (key, name, kind) in [
            (InverterKey::Power, "Power", Kind::Switch),
            (InverterKey::Output, "Output", POWER),
        ] {
            specs.push(EntitySpec {
                key: EntityKey::Inverter {
                    serial: serial.clone(),
                    key,
                },
                name,
                kind,
                device: DeviceRef::Inverter(serial.clone()),
            });
        }
    }
    specs
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use rstest::rstest;

    use crate::entity::{EntityKey, InverterKey, SiteKey, entities};

    #[test]
    fn path_round_trips() {
        let specs = entities(&["482212345678".into()], 5000.0);
        let mut paths = Vec::new();
        for spec in &specs {
            let path = spec.key.path();
            assert_eq!(
                EntityKey::from_path(&path),
                Some(spec.key.clone()),
                "{path}"
            );
            paths.push(path);
        }
        let total = paths.len();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), total, "paths are unique");
    }

    #[test]
    fn entities_lists_site_rows_then_two_per_inverter() {
        let specs = entities(&["s1".into(), "s2".into()], 5000.0);
        assert_eq!(specs.len(), 14 + 4);
        let tail: Vec<String> = specs.iter().skip(14).map(|spec| spec.key.path()).collect();
        assert_eq!(
            tail,
            [
                "inverter/s1/power",
                "inverter/s1/output",
                "inverter/s2/power",
                "inverter/s2/output"
            ]
        );
    }

    #[rstest]
    #[case::empty_serial("inverter//power", None)]
    #[case::plus_in_serial("inverter/a+b/power", None)]
    #[case::hash_in_serial("inverter/a#/power", None)]
    #[case::extra_segment("inverter/a/b/power", None)]
    #[case::unknown_leaf("inverter/a/other", None)]
    #[case::unknown_site("unknown", None)]
    #[case::inverter_output(
        "inverter/x/output",
        Some(EntityKey::Inverter { serial: "x".into(), key: InverterKey::Output })
    )]
    #[case::site_production("production", Some(EntityKey::Site(SiteKey::Production)))]
    fn from_path_matches_exactly(#[case] path: &str, #[case] expected: Option<EntityKey>) {
        assert_eq!(EntityKey::from_path(path), expected);
    }
}

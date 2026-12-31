//! MCP-only permissions. These never change CLI or TUI behavior.

use std::collections::BTreeMap;
use std::path::Path;

use eyre::{Result, WrapErr};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub enum Permission {
    #[serde(rename = "r")]
    Read,
    #[serde(rename = "w")]
    Write,
    #[serde(rename = "x")]
    Disabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// Config groups may cover several separately registered MCP tools.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Dmx,
    WhiteLight,
    Outlet,
    Alert,
    System,
    Smoothiesaur,
    Status,
    Publish,
    Heizung,
    Climate,
    Power,
    Pizzamat,
    Music,
    Strichliste,
    Presence,
}

impl Group {
    pub const ALL: [Self; 15] = [
        Self::Dmx,
        Self::WhiteLight,
        Self::Outlet,
        Self::Alert,
        Self::System,
        Self::Smoothiesaur,
        Self::Status,
        Self::Publish,
        Self::Heizung,
        Self::Climate,
        Self::Power,
        Self::Pizzamat,
        Self::Music,
        Self::Strichliste,
        Self::Presence,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Dmx => "dmx",
            Self::WhiteLight => "white_light",
            Self::Outlet => "outlet",
            Self::Alert => "alert",
            Self::System => "system",
            Self::Smoothiesaur => "smoothiesaur",
            Self::Status => "status",
            Self::Publish => "publish",
            Self::Heizung => "heizung",
            Self::Climate => "climate",
            Self::Power => "power",
            Self::Pizzamat => "pizzamat",
            Self::Music => "music",
            Self::Strichliste => "strichliste",
            Self::Presence => "presence",
        }
    }

    fn supports(self, access: Access) -> bool {
        match access {
            Access::Read => matches!(
                self,
                Self::WhiteLight
                    | Self::Alert
                    | Self::Smoothiesaur
                    | Self::Status
                    | Self::Heizung
                    | Self::Climate
                    | Self::Power
                    | Self::Pizzamat
                    | Self::Music
                    | Self::Strichliste
                    | Self::Presence
            ),
            // Presence is read-only on purpose: a login is announced in the
            // room and belongs to a person, not to an agent.
            Access::Write => !matches!(
                self,
                Self::Status | Self::Climate | Self::Power | Self::Presence
            ),
        }
    }

    /// Every group is read-only unless the config says otherwise. Keep this
    /// match exhaustive: a new group must choose its default deliberately,
    /// and writes always need an explicit `"w"`.
    fn default_permission(self) -> Permission {
        match self {
            Self::Dmx
            | Self::WhiteLight
            | Self::Outlet
            | Self::Alert
            | Self::System
            | Self::Smoothiesaur
            | Self::Status
            | Self::Publish
            | Self::Heizung
            | Self::Climate
            | Self::Power
            | Self::Pizzamat
            | Self::Music
            | Self::Strichliste
            | Self::Presence => Permission::Read,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    tools: BTreeMap<Group, Permission>,
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let text = std::fs::read_to_string(path)
            .wrap_err_with(|| format!("failed to read MCP config {}", path.display()))?;
        toml::from_str(&text).wrap_err_with(|| format!("invalid MCP config {}", path.display()))
    }

    pub fn permission(&self, group: Group) -> Permission {
        self.tools
            .get(&group)
            .copied()
            .unwrap_or_else(|| group.default_permission())
    }

    pub fn allows(&self, group: Group, access: Access) -> bool {
        group.supports(access)
            && match self.permission(group) {
                Permission::Read => access == Access::Read,
                Permission::Write => true,
                Permission::Disabled => false,
            }
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        for group in Group::ALL {
            // Only an explicit entry is a mistake; the read-only default
            // simply leaves write-only groups without tools.
            if self.tools.get(&group) == Some(&Permission::Read) && !group.supports(Access::Read) {
                warnings.push(format!(
                    "MCP group '{}' is write-only; permission 'r' disables it",
                    group.name()
                ));
            }
            if self.allows(group, Access::Write) {
                let risk = match group {
                    Group::Publish => {
                        "ANY MQTT topic and payload can be published, bypassing every other group restriction"
                    }
                    Group::Outlet | Group::Smoothiesaur => {
                        "this is dangerous and might break things"
                    }
                    _ => "the MCP client can change this state",
                };
                warnings.push(format!(
                    "MCP group '{}' is write-enabled: {risk}",
                    group.name()
                ));
            }
        }
        warnings
    }

    /// Tests that exercise write tools opt in to every group at once.
    #[cfg(test)]
    pub(super) fn all_writes() -> Self {
        Self {
            tools: Group::ALL
                .into_iter()
                .map(|group| (group, Permission::Write))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_read_only_for_every_group() {
        let config: Config = toml::from_str("").unwrap();
        for group in Group::ALL {
            assert_eq!(config.permission(group), Permission::Read);
            assert_eq!(
                config.allows(group, Access::Read),
                group.supports(Access::Read)
            );
            assert!(!config.allows(group, Access::Write));
        }
        assert!(config.warnings().is_empty());
    }

    #[test]
    fn permissions_cover_reads_writes_and_disabled_groups() {
        for group in Group::ALL {
            for permission in ["r", "w", "x"] {
                let config: Config =
                    toml::from_str(&format!("[tools]\n{} = '{permission}'", group.name())).unwrap();
                assert_eq!(
                    config.allows(group, Access::Read),
                    permission != "x" && group.supports(Access::Read)
                );
                assert_eq!(
                    config.allows(group, Access::Write),
                    permission == "w" && group.supports(Access::Write)
                );
                let read_warning = config.warnings().iter().any(|w| w.contains("write-only"));
                assert_eq!(
                    read_warning,
                    permission == "r" && !group.supports(Access::Read)
                );
            }
        }
    }

    #[test]
    fn every_write_enabled_group_warns() {
        for group in Group::ALL {
            let config: Config =
                toml::from_str(&format!("[tools]\n{} = 'w'", group.name())).unwrap();
            let warnings = config.warnings();
            assert_eq!(
                warnings.len(),
                usize::from(group.supports(Access::Write)),
                "{warnings:?}"
            );
            if let Some(warning) = warnings.first() {
                assert!(warning.contains(&format!("'{}' is write-enabled", group.name())));
                assert_eq!(warning.contains("ANY MQTT topic"), group == Group::Publish);
            }
        }
    }

    #[test]
    fn rejects_unknown_keys_permissions_and_duplicates() {
        for input in [
            "tool = {}",
            "[tools]\nknbo = 'r'",
            "[tools]\nsubscribe = 'r'",
            "[tools]\nalert = 'rw'",
            "[tools]\nalert = true",
            "[tools]\nalert = 'r'\nalert = 'w'",
        ] {
            assert!(toml::from_str::<Config>(input).is_err(), "{input}");
        }
    }
}

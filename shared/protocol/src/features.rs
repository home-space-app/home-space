pub const BROWSER_LOGIN: &str = "browser_login";

pub const REAUTHENTICATION: &str = "reauthentication";

pub const TWO_FACTOR: &str = "two_factor";

pub const PASSKEYS: &str = "passkeys";

pub const PROTECTED_FOLDERS: &str = "protected_folders";

pub const DEVICE_GROUPS: &str = "device_groups";

pub const DEVICE_UNLOCKERS: &str = "device_unlockers";

pub const DATABASE_SIZE: &str = "database_size";

pub const CLUSTER: &str = "cluster";

pub const DISK_HEALTH: &str = "disk_health";

pub const SERVER_ALERTS: &str = "server_alerts";

pub const GROUPS: &str = "groups";

pub const GROUP_SHARES: &str = "group_shares";

pub const ALL: &[&str] = &[
    BROWSER_LOGIN,
    CLUSTER,
    DATABASE_SIZE,
    DEVICE_GROUPS,
    DEVICE_UNLOCKERS,
    DISK_HEALTH,
    GROUPS,
    GROUP_SHARES,
    PASSKEYS,
    PROTECTED_FOLDERS,
    REAUTHENTICATION,
    SERVER_ALERTS,
    TWO_FACTOR,
];

const DISPLAY_NAMES: &[(&str, &str)] = &[
    (BROWSER_LOGIN, "Sign-in in the browser"),
    (CLUSTER, "Primary and secondary instances"),
    (DATABASE_SIZE, "Database size on the administration page"),
    (DEVICE_GROUPS, "Devices visible to user groups"),
    (DEVICE_UNLOCKERS, "Phones as encryption keys"),
    (DISK_HEALTH, "Disk health on the administration page"),
    (GROUPS, "User groups on the administration page"),
    (GROUP_SHARES, "Sharing with user groups"),
    (PASSKEYS, "Passkeys"),
    (PROTECTED_FOLDERS, "Protected folders"),
    (REAUTHENTICATION, "Confirming sensitive changes"),
    (SERVER_ALERTS, "Server alerts for administrators"),
    (TWO_FACTOR, "Two-factor sign-in"),
];

pub fn display_name(feature: &str) -> &str {
    DISPLAY_NAMES
        .iter()
        .find(|(name, _)| *name == feature)
        .map_or(feature, |(_, display)| display)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_feature_has_a_display_name() {
        for feature in ALL {
            assert!(
                DISPLAY_NAMES.iter().any(|(name, _)| name == feature),
                "{feature} has no display name"
            );
        }
    }

    #[test]
    fn feature_names_are_unique() {
        let mut names = ALL.to_vec();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ALL.len());
    }

    #[test]
    fn an_unknown_feature_shows_its_name() {
        assert_eq!(display_name("from_the_future"), "from_the_future");
    }
}

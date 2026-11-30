use protocol::Version;

pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/home-space-app/home-space/releases/latest";

pub const UPDATE_GUIDE_URL: &str = "https://home-space.app/docs/#update";

pub const TITLE: &str = "New version available";
pub const SKIP: &str = "Skip";
pub const OPEN_WEB: &str = "Open web";
pub const HOW_TO_UPDATE: &str = "How to update";
pub const CHECK_SETTING: &str = "Check for new versions";
pub const CHECK_SETTING_HINT: &str =
    "When the app starts, ask GitHub for the latest release. Nothing else is sent.";
pub const IOS_NOTE: &str = "Update from the source with Xcode.";

pub fn should_offer(installed: &str, latest: &str, skipped: Option<&str>) -> bool {
    let (Some(installed), Some(latest)) = (Version::parse(installed), Version::parse(latest))
    else {
        return false;
    };
    let past_skipped = skipped
        .and_then(Version::parse)
        .is_none_or(|skipped| latest > skipped);
    latest > installed && past_skipped
}

pub fn app_message(latest: &str, installed: &str) -> String {
    format!("Home Space {latest} is out. You have {installed}.")
}

pub fn server_message(latest: &str, installed: &str) -> String {
    format!("Home Space {latest} is out. This server runs {installed}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_release_is_offered() {
        assert!(should_offer("0.13.0", "0.14.0", None));
    }

    #[test]
    fn the_installed_release_is_not_offered() {
        assert!(!should_offer("0.14.0", "0.14.0", None));
    }

    #[test]
    fn an_older_release_is_not_offered() {
        assert!(!should_offer("0.15.0-dev", "0.14.0", None));
    }

    #[test]
    fn a_dev_build_is_offered_its_release() {
        assert!(should_offer("0.14.0-dev", "0.14.0", None));
    }

    #[test]
    fn a_skipped_release_is_not_offered() {
        assert!(!should_offer("0.13.0", "0.14.0", Some("0.14.0")));
    }

    #[test]
    fn a_release_newer_than_the_skipped_one_is_offered() {
        assert!(should_offer("0.13.0", "0.14.1", Some("0.14.0")));
    }

    #[test]
    fn a_tag_that_is_not_a_version_is_not_offered() {
        assert!(!should_offer("0.13.0", "nightly", None));
    }

    #[test]
    fn the_message_names_both_versions() {
        assert_eq!(
            app_message("0.14.0", "0.13.0"),
            "Home Space 0.14.0 is out. You have 0.13.0."
        );
    }
}

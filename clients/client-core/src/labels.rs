use protocol::{
    Device, Node, PLATFORM_ANDROID, PLATFORM_IOS, PLATFORM_LINUX, PLATFORM_MACOS, PLATFORM_WEB,
    PLATFORM_WINDOWS,
};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::format::human_size;

pub const HOME: &str = "Home";

pub const LOST_AND_FOUND: &str = "Lost & Found";

pub const THIS_DEVICE: &str = "This device";

pub const ONLINE: &str = "Online";

const LOCATION_SEPARATOR: &str = " / ";
const PLATFORMS: [(&str, &str); 6] = [
    (PLATFORM_LINUX, "Linux"),
    (PLATFORM_MACOS, "macOS"),
    (PLATFORM_WINDOWS, "Windows"),
    (PLATFORM_WEB, "Web browser"),
    (PLATFORM_ANDROID, "Android"),
    (PLATFORM_IOS, "iOS"),
];

pub fn platform(platform: &str) -> &str {
    PLATFORMS
        .iter()
        .find(|(known, _)| *known == platform)
        .map_or(platform, |(_, label)| label)
}

pub fn device_state(device: &Device) -> String {
    let state = if device.online {
        ONLINE
    } else if device.signed_in {
        "Signed in"
    } else {
        "Signed out"
    };
    match device.uploads {
        0 => state.to_owned(),
        1 => format!("{state} · 1 unfinished upload"),
        count => format!("{state} · {count} unfinished uploads"),
    }
}

pub fn edited_on(edited_on: Option<Uuid>, devices: &[Device]) -> Option<String> {
    let device = devices.iter().find(|device| Some(device.id) == edited_on)?;
    Some(if device.current {
        THIS_DEVICE.to_lowercase()
    } else {
        device.name.clone()
    })
}

pub fn sign_out_question(device: &Device) -> String {
    let name = device.name.as_str();
    match device.uploads {
        0 => format!("Sign out “{name}”?"),
        1 => format!("Sign out “{name}” and cancel its unfinished upload?"),
        count => format!("Sign out “{name}” and cancel its {count} unfinished uploads?"),
    }
}

pub fn remove_question(device: &Device) -> String {
    let name = device.name.as_str();
    match device.uploads {
        0 => format!("Remove “{name}”?"),
        1 => format!("Remove “{name}” and cancel its unfinished upload?"),
        count => format!("Remove “{name}” and cancel its {count} unfinished uploads?"),
    }
}

pub const REMOVE_DEVICE_HINT: &str = "It is signed out and taken off your devices, and files \
     waiting for it are declined. It comes back if you sign in on it again.";

pub fn location_label(location: &[String]) -> String {
    std::iter::once(HOME)
        .chain(location.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(LOCATION_SEPARATOR)
}

pub fn folder_path<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let path = names
        .into_iter()
        .collect::<Vec<_>>()
        .join(LOCATION_SEPARATOR);
    if path.is_empty() {
        HOME.to_owned()
    } else {
        path
    }
}

pub fn files(count: usize) -> String {
    match count {
        1 => "1 file".to_owned(),
        _ => format!("{count} files"),
    }
}

pub fn describe(node: &Node, short_date: impl Fn(OffsetDateTime) -> String) -> String {
    format!(
        "{} · {}",
        short_date(node.updated_at),
        human_size(node.size)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_start_at_home() {
        assert_eq!(location_label(&[]), "Home");
        assert_eq!(
            location_label(&["a".to_owned(), "b".to_owned()]),
            "Home / a / b"
        );
    }

    #[test]
    fn folder_paths_read_from_the_top() {
        assert_eq!(folder_path([]), "Home");
        assert_eq!(
            folder_path(["Documents", "Receipts"]),
            "Documents / Receipts"
        );
    }

    fn device(signed_in: bool, uploads: i64) -> Device {
        Device {
            id: Uuid::nil(),
            name: "Laptop".to_owned(),
            platform: PLATFORM_LINUX.to_owned(),
            created_at: OffsetDateTime::UNIX_EPOCH,
            last_seen_at: OffsetDateTime::UNIX_EPOCH,
            signed_in,
            online: false,
            current: false,
            uploads,
            visibility: Default::default(),
            visible_to: Vec::new(),
            visible_to_groups: Vec::new(),
            version: None,
            compatibility: None,
        }
    }

    #[test]
    fn known_platforms_get_a_name_and_others_are_shown_as_is() {
        assert_eq!(platform(PLATFORM_MACOS), "macOS");
        assert_eq!(platform("desktop"), "desktop");
    }

    #[test]
    fn the_device_state_counts_unfinished_uploads() {
        assert_eq!(device_state(&device(true, 0)), "Signed in");
        assert_eq!(
            device_state(&device(false, 1)),
            "Signed out · 1 unfinished upload"
        );
        assert_eq!(
            device_state(&device(true, 3)),
            "Signed in · 3 unfinished uploads"
        );
    }

    #[test]
    fn an_online_device_says_so_before_its_uploads() {
        let online = Device {
            online: true,
            ..device(true, 1)
        };
        assert_eq!(device_state(&online), "Online · 1 unfinished upload");
    }

    #[test]
    fn an_edit_is_named_after_its_device() {
        let laptop = device(true, 0);
        let this = Device {
            id: Uuid::from_u128(1),
            current: true,
            ..device(true, 0)
        };
        let devices = [laptop, this];

        assert_eq!(
            edited_on(Some(Uuid::nil()), &devices).as_deref(),
            Some("Laptop")
        );
        assert_eq!(
            edited_on(Some(Uuid::from_u128(1)), &devices).as_deref(),
            Some("this device")
        );
        assert_eq!(edited_on(Some(Uuid::from_u128(2)), &devices), None);
        assert_eq!(edited_on(None, &devices), None);
    }

    #[test]
    fn signing_out_says_what_it_cancels() {
        assert_eq!(sign_out_question(&device(true, 0)), "Sign out “Laptop”?");
        assert_eq!(
            sign_out_question(&device(true, 2)),
            "Sign out “Laptop” and cancel its 2 unfinished uploads?"
        );
    }

    #[test]
    fn removing_says_what_it_cancels() {
        assert_eq!(remove_question(&device(true, 0)), "Remove “Laptop”?");
        assert_eq!(
            remove_question(&device(false, 1)),
            "Remove “Laptop” and cancel its unfinished upload?"
        );
    }

    #[test]
    fn file_counts_agree_with_the_number() {
        assert_eq!(files(1), "1 file");
        assert_eq!(files(0), "0 files");
        assert_eq!(files(3), "3 files");
    }
}

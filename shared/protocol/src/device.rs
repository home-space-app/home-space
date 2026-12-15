use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{Compatibility, GroupId, GroupRef, UserId};

pub const PLATFORM_LINUX: &str = "desktop-linux";
pub const PLATFORM_MACOS: &str = "desktop-macos";
pub const PLATFORM_WINDOWS: &str = "desktop-windows";
pub const PLATFORM_WEB: &str = "web";
pub const PLATFORM_ANDROID: &str = "android";
pub const PLATFORM_IOS: &str = "ios";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: Uuid,
    pub name: String,
    pub platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: Uuid,
    pub name: String,
    pub platform: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub last_seen_at: OffsetDateTime,
    pub signed_in: bool,
    #[serde(default)]
    pub online: bool,
    pub current: bool,
    pub uploads: i64,
    #[serde(default)]
    pub visibility: DeviceVisibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_to: Vec<UserRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_to_groups: Vec<GroupRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compatibility: Option<Compatibility>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameDevice {
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "lowercase")
)]
#[serde(rename_all = "lowercase")]
pub enum DeviceVisibility {
    #[default]
    Owner,
    Hidden,
    Everyone,
    Users,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "server", derive(sqlx::FromRow))]
pub struct UserRef {
    pub id: UserId,
    pub username: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetDeviceVisibility {
    pub visibility: DeviceVisibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub users: Vec<UserId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<GroupId>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetDevice {
    pub id: Uuid,
    pub name: String,
    pub platform: String,
    pub signed_in: bool,
    pub online: bool,
    #[serde(default)]
    pub current: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferTarget {
    pub user: UserRef,
    pub own: bool,
    pub devices: Vec<TargetDevice>,
}

#[cfg(test)]
mod tests {
    use crate::LoginRequest;

    #[test]
    fn a_login_without_a_device_is_still_accepted() {
        let request: LoginRequest =
            serde_json::from_str(r#"{"username":"alice","password":"pw"}"#).expect("json");
        assert_eq!(request.device, None);
    }
}

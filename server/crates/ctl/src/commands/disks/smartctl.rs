use std::{
    io::ErrorKind,
    process::{Command, Output},
};

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::Value;

use disk_health::CollectedDisk;
use protocol::DiskReading;

const SMARTCTL: &str = "smartctl";
const SCAN_ARGS: [&str; 2] = ["--scan-open", "--json"];
/// Every SMART log, without waking a disk that sleeps.
const READ_ARGS: [&str; 4] = ["--json=c", "-x", "-n", "standby"];
const DEVICE_TYPE_FLAG: &str = "-d";
/// Exit status bit 1: smartctl could not open the device.
const DEVICE_OPEN_FAILED: i32 = 1 << 1;
/// Sections of smartctl's JSON that hold SMART data, one per kind of disk.
const SMART_DATA_KEYS: [&str; 4] = [
    "ata_smart_attributes",
    "nvme_smart_health_information_log",
    "scsi_grown_defect_list",
    "scsi_error_counter_log",
];
const NO_SMART_DATA: &str = "smartctl got no SMART data from this disk";
const MESSAGE_SEPARATOR: &str = "; ";

/// A device `smartctl --scan-open` found.
#[derive(Debug, PartialEq, Eq, Deserialize)]
pub struct ScannedDevice {
    pub name: String,
    #[serde(rename = "type")]
    pub device_type: String,
    #[serde(default)]
    pub open_error: Option<String>,
}

/// What a disk's reading amounts to for the report.
#[derive(Debug, PartialEq, Eq)]
pub struct Classified {
    pub status: DiskReading,
    pub message: Option<String>,
}

/// smartctl's JSON listing the disks and the pass-through type each needs.
pub fn scan() -> Result<Value> {
    let out = smartctl(&SCAN_ARGS)?;
    serde_json::from_slice(&out.stdout).context("reading the JSON of smartctl --scan-open")
}

pub fn parse_scan(scan: &Value) -> Result<Vec<ScannedDevice>> {
    scan.get("devices").map_or_else(
        || Ok(Vec::new()),
        |devices| {
            Vec::<ScannedDevice>::deserialize(devices).context("reading the devices smartctl found")
        },
    )
}

/// Reads one disk; a disk smartctl cannot read is reported with the reason, never left out.
pub fn read_disk(device: &ScannedDevice) -> CollectedDisk {
    if let Some(error) = &device.open_error {
        return unread(device, error.clone());
    }
    match read_smart(device) {
        Ok((json, exit)) => answered(device, json, exit),
        Err(err) => unread(device, format!("{err:#}")),
    }
}

fn read_smart(device: &ScannedDevice) -> Result<(Value, i32)> {
    let device_args = [DEVICE_TYPE_FLAG, &device.device_type, &device.name];
    let out = smartctl(&[&READ_ARGS[..], &device_args].concat())?;
    let exit = out
        .status
        .code()
        .with_context(|| format!("smartctl was stopped by a signal reading {}", device.name))?;
    let json = serde_json::from_slice(&out.stdout).with_context(|| {
        format!(
            "smartctl printed no JSON for {} (exit {exit}): {}",
            device.name,
            String::from_utf8_lossy(&out.stderr).trim()
        )
    })?;
    Ok((json, exit))
}

fn smartctl(args: &[&str]) -> Result<Output> {
    Command::new(SMARTCTL)
        .args(args)
        .output()
        .map_err(|err| match err.kind() {
            ErrorKind::NotFound => {
                anyhow::anyhow!("smartctl is not installed; install smartmontools")
            }
            _ => anyhow::Error::new(err).context("running smartctl"),
        })
}

fn answered(device: &ScannedDevice, smartctl: Value, exit: i32) -> CollectedDisk {
    let Classified { status, message } =
        classify(&smartctl, exit, disk_health::is_standby(&smartctl));
    CollectedDisk {
        identity: disk_health::identity(&smartctl, &device.name),
        device: device.name.clone(),
        roles: Vec::new(),
        status,
        message,
        smartctl_exit: Some(exit),
        smartctl: Some(smartctl),
    }
}

fn unread(device: &ScannedDevice, message: String) -> CollectedDisk {
    CollectedDisk {
        identity: disk_health::identity(&Value::Null, &device.name),
        device: device.name.clone(),
        roles: Vec::new(),
        status: DiskReading::Error,
        message: Some(message),
        smartctl_exit: None,
        smartctl: None,
    }
}

/// Sorts smartctl's answer: asleep, could not open the disk, no SMART data, or read.
pub fn classify(smartctl: &Value, exit: i32, asleep: bool) -> Classified {
    if asleep {
        return Classified {
            status: DiskReading::Standby,
            message: None,
        };
    }
    if exit & DEVICE_OPEN_FAILED != 0 {
        return Classified {
            status: DiskReading::Error,
            message: Some(
                messages(smartctl)
                    .unwrap_or_else(|| format!("smartctl could not open the device (exit {exit})")),
            ),
        };
    }
    if has_smart_data(smartctl) {
        return Classified {
            status: DiskReading::Ok,
            message: None,
        };
    }
    Classified {
        status: DiskReading::Unsupported,
        message: Some(messages(smartctl).unwrap_or_else(|| NO_SMART_DATA.to_owned())),
    }
}

fn has_smart_data(smartctl: &Value) -> bool {
    let unavailable = smartctl
        .pointer("/smart_support/available")
        .and_then(Value::as_bool)
        == Some(false);
    !unavailable
        && SMART_DATA_KEYS
            .iter()
            .any(|key| smartctl.get(key).is_some())
}

fn messages(smartctl: &Value) -> Option<String> {
    let messages: Vec<&str> = smartctl
        .pointer("/smartctl/messages")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|message| message.get("string").and_then(Value::as_str))
        .collect();
    (!messages.is_empty()).then(|| messages.join(MESSAGE_SEPARATOR))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn device_open_failed() -> Value {
        json!({
            "smartctl": {
                "version": [7, 5],
                "messages": [{
                    "string": "Smartctl open device: /dev/nvme0 failed: Permission denied",
                    "severity": "error"
                }],
                "exit_status": 2
            }
        })
    }

    #[test]
    fn the_scan_lists_devices_with_their_type_and_open_errors() {
        let scan = json!({
            "smartctl": { "version": [7, 5], "exit_status": 0 },
            "devices": [
                { "name": "/dev/sda", "info_name": "/dev/sda [SAT]", "type": "sat", "protocol": "ATA" },
                { "name": "/dev/nvme0", "info_name": "/dev/nvme0", "type": "nvme", "protocol": "NVMe",
                  "open_error": "Permission denied" }
            ]
        });
        assert_eq!(
            parse_scan(&scan).expect("devices"),
            [
                ScannedDevice {
                    name: "/dev/sda".to_owned(),
                    device_type: "sat".to_owned(),
                    open_error: None,
                },
                ScannedDevice {
                    name: "/dev/nvme0".to_owned(),
                    device_type: "nvme".to_owned(),
                    open_error: Some("Permission denied".to_owned()),
                },
            ]
        );
    }

    #[test]
    fn a_scan_without_devices_finds_no_disks() {
        let scan = json!({ "smartctl": { "version": [7, 5], "exit_status": 0 } });
        assert_eq!(parse_scan(&scan).expect("devices"), []);
    }

    #[test]
    fn a_disk_with_smart_attributes_is_read() {
        let ata = json!({
            "smart_support": { "available": true, "enabled": true },
            "smart_status": { "passed": true },
            "ata_smart_attributes": { "revision": 16, "table": [] }
        });
        assert_eq!(
            classify(&ata, 0, false),
            Classified {
                status: DiskReading::Ok,
                message: None
            }
        );
    }

    #[test]
    fn an_nvme_health_log_counts_as_smart_data_even_with_exit_bits_set() {
        let nvme = json!({ "nvme_smart_health_information_log": { "critical_warning": 0 } });
        assert_eq!(classify(&nvme, 4, false).status, DiskReading::Ok);
    }

    #[test]
    fn a_sleeping_disk_is_in_standby_whatever_the_exit_status() {
        assert_eq!(
            classify(&json!({}), 2, true),
            Classified {
                status: DiskReading::Standby,
                message: None
            }
        );
    }

    #[test]
    fn a_device_that_does_not_open_is_an_error_with_smartctls_words() {
        assert_eq!(
            classify(&device_open_failed(), 2, false),
            Classified {
                status: DiskReading::Error,
                message: Some(
                    "Smartctl open device: /dev/nvme0 failed: Permission denied".to_owned()
                ),
            }
        );
    }

    #[test]
    fn a_bridge_without_smart_is_unsupported_with_smartctls_messages() {
        let bridge = json!({
            "smartctl": {
                "messages": [
                    { "string": "Read Device Identity failed: scsi error unsupported field", "severity": "error" },
                    { "string": "SMART support is: Unavailable", "severity": "information" }
                ]
            },
            "smart_support": { "available": false },
            "ata_smart_attributes": { "table": [] }
        });
        assert_eq!(
            classify(&bridge, 4, false),
            Classified {
                status: DiskReading::Unsupported,
                message: Some(
                    "Read Device Identity failed: scsi error unsupported field; SMART support \
                     is: Unavailable"
                        .to_owned()
                ),
            }
        );
    }

    #[test]
    fn a_disk_without_smart_sections_or_messages_says_so() {
        let classified = classify(&json!({ "model_name": "USB Flash" }), 0, false);
        assert_eq!(classified.status, DiskReading::Unsupported);
        assert_eq!(classified.message.as_deref(), Some(NO_SMART_DATA));
    }
}

//! The parser and rules against smartctl output as recorded from real disks.

use serde_json::Value;
use time::{Duration, OffsetDateTime};

use disk_health::{
    Assessment, Metrics, Reading, Sample, assess, codes, disk_label, health_message, identity,
    is_standby, parse_reading, smartctl_version,
};
use protocol::{DiskHealth, DiskKind, DiskRole, FindingLevel};

const NOW: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;
const HEALTHY_HDD: &str = include_str!("fixtures/sata_hdd_healthy.json");
const REALLOCATED_HDD: &str = include_str!("fixtures/sata_hdd_reallocated_pending.json");
const FAILING_HDD: &str = include_str!("fixtures/sata_hdd_failing.json");
const WORN_SSD: &str = include_str!("fixtures/sata_ssd_worn.json");
const USB_CRC_ERRORS: &str = include_str!("fixtures/usb_sata_crc_errors.json");
const HEALTHY_NVME: &str = include_str!("fixtures/nvme_healthy.json");
const NVME_SPARE_WARNING: &str = include_str!("fixtures/nvme_spare_warning.json");
const SAS_HDD: &str = include_str!("fixtures/scsi_sas_hdd.json");
const UNSUPPORTED_BRIDGE: &str = include_str!("fixtures/usb_bridge_unsupported.json");
const STANDBY: &str = include_str!("fixtures/sata_hdd_standby.json");
const ALL: [&str; 10] = [
    HEALTHY_HDD,
    REALLOCATED_HDD,
    FAILING_HDD,
    WORN_SSD,
    USB_CRC_ERRORS,
    HEALTHY_NVME,
    NVME_SPARE_WARNING,
    SAS_HDD,
    UNSUPPORTED_BRIDGE,
    STANDBY,
];

fn json(fixture: &str) -> Value {
    serde_json::from_str(fixture).expect("fixture is JSON")
}

fn reading(fixture: &str) -> Reading {
    parse_reading(&json(fixture), None)
}

fn days_ago(days: i64, metrics: Metrics) -> Sample {
    Sample {
        taken_at: NOW - Duration::days(days),
        metrics,
    }
}

fn codes_of(assessment: &Assessment) -> Vec<&str> {
    assessment
        .findings
        .iter()
        .map(|finding| finding.code.as_str())
        .collect()
}

#[test]
fn a_healthy_sata_hdd_is_read_and_ok() {
    let disk = reading(HEALTHY_HDD);
    assert_eq!(disk.kind, DiskKind::AtaHdd);
    assert_eq!(disk.model.as_deref(), Some("WDC WD40EFRX-68N32N0"));
    assert_eq!(disk.serial.as_deref(), Some("WD-WCC7K4ZJ8T2L"));
    assert_eq!(disk.firmware.as_deref(), Some("82.00A82"));
    assert_eq!(disk.capacity_bytes, Some(4_000_787_030_016));
    assert_eq!(disk.temperature_limit_c, Some(60));
    assert_eq!(disk.metrics.power_on_hours, Some(28_734));
    assert_eq!(disk.metrics.temperature_c, Some(32));
    assert_eq!(disk.metrics.reallocated, Some(0));
    assert_eq!(disk.metrics.error_log_entries, Some(0));
    let assessment = assess(&disk, &[], NOW);
    assert_eq!(assessment.health, DiskHealth::Ok);
    assert!(assessment.findings.is_empty());
}

#[test]
fn a_disk_with_a_wwn_is_known_by_it() {
    assert_eq!(
        identity(&json(HEALTHY_HDD), "/dev/sda"),
        "wwn:50014ee2b5a4c3d1"
    );
}

#[test]
fn reallocated_and_pending_sectors_are_watched_on_first_sight() {
    let disk = reading(REALLOCATED_HDD);
    assert_eq!(disk.metrics.reallocated, Some(24));
    assert_eq!(disk.metrics.pending, Some(8));
    assert_eq!(disk.metrics.temperature_c, Some(38));
    let assessment = assess(&disk, &[], NOW);
    assert_eq!(assessment.health, DiskHealth::Watch);
    assert_eq!(
        codes_of(&assessment),
        [codes::REALLOCATED_SECTORS, codes::PENDING_SECTORS]
    );
}

#[test]
fn reallocated_sectors_that_grew_this_week_mean_replace() {
    let week_ago = Metrics {
        reallocated: Some(8),
        pending: Some(0),
        ..Metrics::default()
    };
    let assessment = assess(&reading(REALLOCATED_HDD), &[days_ago(7, week_ago)], NOW);
    assert_eq!(assessment.health, DiskHealth::Replace);
    let label = disk_label(&[DiskRole::Data], Some("WD Red"), Some(4_000_787_030_016));
    assert_eq!(
        health_message(&label, &assessment),
        "The data disk (WD Red 4 TB) has 24 reallocated sectors, up from 8 a week ago. \
         It has 8 pending sectors, up from 0 a week ago. \
         Plan to replace it and check that your backup is current."
    );
}

#[test]
fn a_failing_drive_says_so_in_every_way_it_can() {
    let disk = reading(FAILING_HDD);
    assert_eq!(disk.passed, Some(false));
    assert!(disk.exit_status.disk_failing());
    assert!(disk.exit_status.prefail_at_threshold());
    assert_eq!(disk.failing_now, ["Reallocated_Sector_Ct"]);
    assert!(disk.last_self_test_failed);
    assert_eq!(disk.metrics.error_log_entries, Some(412));
    let assessment = assess(&disk, &[], NOW);
    assert_eq!(assessment.health, DiskHealth::Failing);
    for code in [
        codes::SMART_FAILED,
        codes::ATTRIBUTE_FAILING,
        codes::SELF_TEST_FAILED,
        codes::PENDING_SECTORS,
    ] {
        assert!(
            codes_of(&assessment).contains(&code),
            "{code} in {assessment:?}"
        );
    }
    assert_eq!(assessment.findings[0].level, FindingLevel::Failing);
}

#[test]
fn a_worn_sata_ssd_is_watched_from_its_device_statistics() {
    let disk = reading(WORN_SSD);
    assert_eq!(disk.kind, DiskKind::AtaSsd);
    assert_eq!(disk.metrics.percentage_used, Some(87));
    assert_eq!(disk.metrics.bytes_written, Some(509_765_625_000 * 512));
    assert_eq!(disk.metrics.program_erase_failures, Some(0));
    let assessment = assess(&disk, &[], NOW);
    assert_eq!(assessment.health, DiskHealth::Watch);
    assert_eq!(codes_of(&assessment), [codes::WEAR]);
}

#[test]
fn crc_errors_behind_a_usb_bridge_are_a_connection_problem() {
    let disk = reading(USB_CRC_ERRORS);
    assert_eq!(disk.metrics.crc_errors, Some(37));
    let earlier = Metrics {
        crc_errors: Some(2),
        ..Metrics::default()
    };
    let assessment = assess(&disk, &[days_ago(7, earlier)], NOW);
    assert_eq!(codes_of(&assessment), [codes::CONNECTION]);
    assert_eq!(assessment.health, DiskHealth::Ok);
}

#[test]
fn a_disk_without_a_wwn_is_known_by_model_and_serial() {
    assert_eq!(
        identity(&json(USB_CRC_ERRORS), "/dev/sdb"),
        "serial:WDC WD40EDAZ-11SLVB0:WD-WX12D80ABCDE"
    );
}

#[test]
fn a_healthy_nvme_disk_is_read_and_ok() {
    let disk = reading(HEALTHY_NVME);
    assert_eq!(disk.kind, DiskKind::Nvme);
    assert_eq!(disk.capacity_bytes, Some(1_000_204_886_016));
    assert_eq!(disk.critical_warning, Some(0));
    assert_eq!(disk.available_spare_threshold, Some(10));
    assert_eq!(disk.temperature_limit_c, Some(85));
    assert_eq!(disk.metrics.bytes_written, Some(23_456_789 * 512_000));
    assert_eq!(disk.metrics.unsafe_shutdowns, Some(56));
    assert_eq!(disk.metrics.error_log_entries, Some(120));
    assert_eq!(disk.metrics.percentage_used, Some(2));
    assert_eq!(assess(&disk, &[], NOW).health, DiskHealth::Ok);
}

#[test]
fn an_nvme_disk_out_of_spare_with_media_errors_is_failing() {
    let disk = reading(NVME_SPARE_WARNING);
    assert_eq!(disk.critical_warning, Some(1));
    assert_eq!(disk.metrics.media_errors, Some(12));
    assert_eq!(disk.metrics.available_spare, Some(4));
    let assessment = assess(&disk, &[], NOW);
    assert_eq!(assessment.health, DiskHealth::Failing);
    assert_eq!(
        codes_of(&assessment),
        [
            codes::SPARE_BELOW_THRESHOLD,
            codes::AVAILABLE_SPARE,
            codes::MEDIA_ERRORS
        ]
    );
}

#[test]
fn a_sas_disk_reports_grown_defects_and_uncorrected_errors() {
    let disk = reading(SAS_HDD);
    assert_eq!(disk.kind, DiskKind::Scsi);
    assert_eq!(disk.model.as_deref(), Some("SEAGATE ST4000NM0023"));
    assert_eq!(disk.temperature_limit_c, Some(68));
    assert_eq!(disk.metrics.power_on_hours, Some(41_234));
    assert_eq!(disk.metrics.reallocated, Some(3));
    assert_eq!(disk.metrics.reported_uncorrect, Some(0));
    let assessment = assess(&disk, &[], NOW);
    assert_eq!(codes_of(&assessment), [codes::GROWN_DEFECTS]);
    assert_eq!(assessment.health, DiskHealth::Watch);
}

#[test]
fn a_usb_bridge_that_refuses_smart_leaves_health_unknown() {
    let disk = parse_reading(&json(UNSUPPORTED_BRIDGE), Some(1));
    assert_eq!(disk.kind, DiskKind::Unknown);
    let assessment = assess(&disk, &[], NOW);
    assert_eq!(assessment.health, DiskHealth::Unknown);
    assert_eq!(codes_of(&assessment), [codes::UNMONITORED]);
    assert_eq!(
        identity(&json(UNSUPPORTED_BRIDGE), "/dev/sdb"),
        "device:/dev/sdb"
    );
}

#[test]
fn only_a_skipped_sleeping_disk_is_in_standby() {
    let standby: Vec<bool> = ALL
        .iter()
        .map(|fixture| is_standby(&json(fixture)))
        .collect();
    let expected: Vec<bool> = ALL.iter().map(|fixture| *fixture == STANDBY).collect();
    assert_eq!(standby, expected);
}

#[test]
fn every_recording_names_its_smartctl_version() {
    for fixture in ALL {
        assert_eq!(smartctl_version(&json(fixture)).as_deref(), Some("7.3"));
    }
}

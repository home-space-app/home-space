//! Stable identifiers of the findings, as stored and sent to clients.

/// A growing CRC error count: the cable, enclosure or USB bridge, not the disk.
pub const CONNECTION: &str = "connection";
/// The disk gave no SMART data, so nothing about its health is known.
pub const UNMONITORED: &str = "unmonitored";

/// The drive's own overall verdict failed (`smart_status.passed == false`).
pub const SMART_FAILED: &str = "smart_failed";
/// ATA attributes are at or below their failure threshold now.
pub const ATTRIBUTE_FAILING: &str = "attribute_failing";
/// Prefail ATA attributes were at or below their failure threshold in the past.
pub const ATTRIBUTE_FAILED_IN_PAST: &str = "attribute_failed_in_past";
pub const SELF_TEST_FAILED: &str = "self_test_failed";

pub const REALLOCATED_SECTORS: &str = "reallocated_sectors";
pub const PENDING_SECTORS: &str = "pending_sectors";
pub const OFFLINE_UNCORRECTABLE: &str = "offline_uncorrectable";
pub const REPORTED_UNCORRECT: &str = "reported_uncorrect";
pub const SPIN_RETRY: &str = "spin_retry";
pub const PROGRAM_ERASE_FAILURES: &str = "program_erase_failures";
/// The ATA error log grew.
pub const ERROR_LOG: &str = "error_log";
/// SSD or NVMe wear against the rated endurance.
pub const WEAR: &str = "wear";

/// NVMe `critical_warning` bit 0: the spare capacity fell below the drive's threshold.
pub const SPARE_BELOW_THRESHOLD: &str = "spare_below_threshold";
/// NVMe `critical_warning` bit 1.
pub const TEMPERATURE_WARNING: &str = "temperature_warning";
/// NVMe `critical_warning` bit 2.
pub const RELIABILITY_DEGRADED: &str = "reliability_degraded";
/// NVMe `critical_warning` bit 3.
pub const READ_ONLY: &str = "read_only";
/// NVMe `critical_warning` bit 4.
pub const BACKUP_FAILED: &str = "volatile_memory_backup_failed";
pub const AVAILABLE_SPARE: &str = "available_spare";
pub const MEDIA_ERRORS: &str = "media_errors";
/// Power losses or USB disconnects; informational, it never changes the disk's health.
pub const UNSAFE_SHUTDOWNS: &str = "unsafe_shutdowns";

/// SCSI grown defect list, the SCSI counterpart of reallocated sectors.
pub const GROWN_DEFECTS: &str = "grown_defects";
/// SCSI uncorrected read, write and verify errors.
pub const UNCORRECTED_ERRORS: &str = "uncorrected_errors";

/// Hotter than the drive's limit for two checks in a row.
pub const TEMPERATURE: &str = "temperature";

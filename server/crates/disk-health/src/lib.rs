//! Reads SMART data as `smartctl --json` reports it and decides how healthy a disk is.
//!
//! No I/O: the collector on the host (`homespace-ctl disks`) and the server's monitor both use
//! it, so the rules improve with a server update and are tested against recorded smartctl output.

mod alerts;
mod assess;
pub mod codes;
mod describe;
mod report;
mod smart;

pub use alerts::{
    Change, Decision, FAILING_REMINDER, Notice, Observed, OpenAlert, REPLACE_REMINDER, decide,
    reminder_interval,
};
pub use assess::{Assessment, Sample, assess, unreadable};
pub use describe::{disk_label, finding_message, health_message};
pub use report::{CollectedDisk, CollectorReport, REPORT_FILE, REPORT_FORMAT, ReportError};
pub use smart::{
    ExitStatus, Metrics, Reading, identity, is_standby, parse_reading, smartctl_version,
};

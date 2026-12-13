use std::{io::ErrorKind, time::SystemTime};

use time::OffsetDateTime;

use disk_health::{CollectorReport, REPORT_FILE};

use crate::{Monitor, MonitorError};

impl Monitor {
    /// Reads the collector's report from the drop directory when it changed since the last read,
    /// and ingests it. Returns whether a new report was taken.
    pub async fn read_drop_file(&self, now: OffsetDateTime) -> Result<bool, MonitorError> {
        let path = self.drop_dir.join(REPORT_FILE);
        let modified = match tokio::fs::metadata(&path).await {
            Ok(metadata) => metadata.modified()?,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err.into()),
        };
        if self.last_read_modified() == Some(modified) {
            return Ok(false);
        }
        self.remember_read(modified);
        let text = tokio::fs::read_to_string(&path).await?;
        let report = CollectorReport::parse(&text)?;
        self.ingest(&report, now).await
    }

    fn last_read_modified(&self) -> Option<SystemTime> {
        self.last_read_report
            .lock()
            .map_or(None, |last_read| *last_read)
    }

    /// Remembered before parsing, so a broken file is reported once rather than every minute.
    fn remember_read(&self, modified: SystemTime) {
        if let Ok(mut last_read) = self.last_read_report.lock() {
            *last_read = Some(modified);
        }
    }
}

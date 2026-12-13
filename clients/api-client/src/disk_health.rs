use protocol::{
    AlertTestResult, Disk, DiskSample, DiskSamplesQuery, DisksOverview, ServerAlert, UpdateDisk,
    paths,
};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{ApiError, Client};

fn disk_path(id: Uuid) -> String {
    format!("{}/{id}", paths::ADMIN_DISKS)
}

fn disk_samples_path(id: Uuid) -> String {
    format!("{}/samples", disk_path(id))
}

fn disk_report_path(id: Uuid) -> String {
    format!("{}/report", disk_path(id))
}

fn alert_acknowledgement_path(id: Uuid) -> String {
    format!("{}/{id}/acknowledgement", paths::ADMIN_ALERTS)
}

impl Client {
    pub async fn disks(&self) -> Result<DisksOverview, ApiError> {
        self.send_json(|| self.http().get(self.url(paths::ADMIN_DISKS)))
            .await
    }

    pub async fn disk_samples(
        &self,
        id: Uuid,
        since: Option<OffsetDateTime>,
    ) -> Result<Vec<DiskSample>, ApiError> {
        let query = DiskSamplesQuery { since };
        self.send_json(|| {
            self.http()
                .get(self.url(&disk_samples_path(id)))
                .query(&query)
        })
        .await
    }

    /// smartctl's own JSON output from the disk's latest check.
    pub async fn disk_report(&self, id: Uuid) -> Result<serde_json::Value, ApiError> {
        self.send_json(|| self.http().get(self.url(&disk_report_path(id))))
            .await
    }

    /// Marks a disk as taken out of the server: its alerts are resolved and it is hidden.
    pub async fn retire_disk(&self, id: Uuid) -> Result<Disk, ApiError> {
        let request = UpdateDisk {
            retired: Some(true),
        };
        self.send_json(|| self.http().patch(self.url(&disk_path(id))).json(&request))
            .await
    }

    pub async fn server_alerts(&self) -> Result<Vec<ServerAlert>, ApiError> {
        self.send_json(|| self.http().get(self.url(paths::ADMIN_ALERTS)))
            .await
    }

    pub async fn acknowledge_alert(&self, id: Uuid) -> Result<ServerAlert, ApiError> {
        self.send_json(|| self.http().post(self.url(&alert_acknowledgement_path(id))))
            .await
    }

    pub async fn send_test_alert(&self) -> Result<AlertTestResult, ApiError> {
        self.send_json(|| self.http().post(self.url(paths::ADMIN_ALERTS_TEST)))
            .await
    }
}

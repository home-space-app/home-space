use protocol::{Device, RenameDevice, UploadInfo, UploadsQuery, paths};
use uuid::Uuid;

use crate::{ApiError, Client, client::expect_success};

impl Client {
    pub async fn devices(&self) -> Result<Vec<Device>, ApiError> {
        self.send_json(|| self.http().get(self.url(paths::DEVICES)))
            .await
    }

    pub async fn rename_device(&self, id: Uuid, name: &str) -> Result<(), ApiError> {
        let request = RenameDevice {
            name: name.to_owned(),
        };
        let response = self
            .send(|| {
                self.http()
                    .patch(self.url(&paths::device(id)))
                    .json(&request)
            })
            .await?;
        expect_success(response).await
    }

    pub async fn sign_out_device(&self, id: Uuid) -> Result<(), ApiError> {
        let response = self
            .send(|| self.http().delete(self.url(&paths::device_sessions(id))))
            .await?;
        expect_success(response).await
    }

    pub async fn remove_device(&self, id: Uuid) -> Result<(), ApiError> {
        let response = self
            .send(|| self.http().delete(self.url(&paths::device(id))))
            .await?;
        expect_success(response).await
    }

    pub async fn uploads(&self, this_device: bool) -> Result<Vec<UploadInfo>, ApiError> {
        let query = UploadsQuery { this_device };
        self.send_json(|| self.http().get(self.url(paths::UPLOADS)).query(&query))
            .await
    }
}

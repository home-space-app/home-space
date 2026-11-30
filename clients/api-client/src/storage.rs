use protocol::{ServerStatus, Storage, paths};

use crate::{ApiError, Client};

impl Client {
    pub async fn storage(&self) -> Result<Storage, ApiError> {
        self.send_json(|| self.http().get(self.url(paths::STORAGE)))
            .await
    }

    pub async fn server_status(&self) -> Result<ServerStatus, ApiError> {
        self.send_json(|| self.http().get(self.url(paths::ADMIN_STATUS)))
            .await
    }
}

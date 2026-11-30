use protocol::{DuplicatesReport, paths};

use crate::{ApiError, Client};

impl Client {
    pub async fn duplicates(&self) -> Result<DuplicatesReport, ApiError> {
        self.send_json(|| self.http().get(self.url(paths::DUPLICATES)))
            .await
    }
}

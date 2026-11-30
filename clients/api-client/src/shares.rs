use protocol::{CreateShare, NodeId, Share, SharesQuery, UpdateShare, paths};
use uuid::Uuid;

use crate::{ApiError, Client, client::expect_success};

impl Client {
    pub async fn create_share(&self, request: &CreateShare) -> Result<Share, ApiError> {
        self.send_json(|| self.http().post(self.url(paths::SHARES)).json(request))
            .await
    }

    pub async fn shares(&self, node_id: Option<NodeId>) -> Result<Vec<Share>, ApiError> {
        let query = SharesQuery { node_id };
        self.send_json(|| self.http().get(self.url(paths::SHARES)).query(&query))
            .await
    }

    pub async fn update_share(&self, id: Uuid, request: &UpdateShare) -> Result<Share, ApiError> {
        self.send_json(|| self.http().patch(self.url(&paths::share(id))).json(request))
            .await
    }

    pub async fn delete_share(&self, id: Uuid) -> Result<(), ApiError> {
        let response = self
            .send(|| self.http().delete(self.url(&paths::share(id))))
            .await?;
        expect_success(response).await
    }

    pub fn share_url(&self, token: &str) -> String {
        self.url(&paths::web_share(token))
    }
}

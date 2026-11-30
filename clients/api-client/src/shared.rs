use protocol::{CopyShared, Node, NodeId, ReceivedShare, SharedFolderQuery, SharedNode, paths};
use uuid::Uuid;

use crate::{ApiError, Client};

impl Client {
    pub async fn shared_with_me(&self) -> Result<Vec<ReceivedShare>, ApiError> {
        self.send_json(|| self.http().get(self.url(paths::SHARED)))
            .await
    }

    pub async fn shared_children(
        &self,
        share: Uuid,
        parent: NodeId,
    ) -> Result<Vec<SharedNode>, ApiError> {
        let query = SharedFolderQuery { parent_id: parent };
        self.send_json(|| {
            self.http()
                .get(self.url(&paths::shared_nodes(share)))
                .query(&query)
        })
        .await
    }

    pub async fn copy_shared(
        &self,
        share: Uuid,
        node_ids: Vec<NodeId>,
        parent: Option<NodeId>,
    ) -> Result<Vec<Node>, ApiError> {
        let request = CopyShared {
            node_ids,
            parent_id: parent,
        };
        self.send_json(|| {
            self.http()
                .post(self.url(&paths::shared_copy(share)))
                .json(&request)
        })
        .await
    }

    pub fn received_file_url(&self, share: Uuid, node: NodeId, ticket: &str) -> String {
        format!(
            "{}?{}={ticket}",
            self.url(&paths::shared_file_content(share, node)),
            paths::TICKET_PARAM
        )
    }

    pub fn received_archive_url(
        &self,
        share: Uuid,
        folder: Option<NodeId>,
        ticket: &str,
    ) -> String {
        let base = format!(
            "{}?{}={ticket}",
            self.url(&paths::shared_archive(share)),
            paths::TICKET_PARAM
        );
        match folder {
            Some(folder) => format!("{base}&{}={folder}", paths::SHARE_FOLDER_PARAM),
            None => base,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn download_shared(
        &self,
        share: Uuid,
        node: NodeId,
    ) -> Result<reqwest::Response, ApiError> {
        let response = self
            .send(|| {
                self.http()
                    .get(self.url(&paths::shared_file_content(share, node)))
            })
            .await?;
        if response.status().is_success() {
            Ok(response)
        } else {
            Err(crate::client::error_from(response).await)
        }
    }
}

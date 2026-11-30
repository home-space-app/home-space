use reqwest::RequestBuilder;

use protocol::{
    NodeId, PublicShare, ShareAccess, SharedFolderQuery, SharedNode, UnlockShare, paths,
};

use crate::{ApiError, Client, client::decode};

impl Client {
    pub async fn public_share(
        &self,
        token: &str,
        access: Option<&str>,
    ) -> Result<PublicShare, ApiError> {
        let request = self.http().get(self.url(&paths::public_share(token)));
        decode(with_access(request, access).send().await?).await
    }

    pub async fn unlock_share(&self, token: &str, password: &str) -> Result<ShareAccess, ApiError> {
        let request = UnlockShare {
            password: password.to_owned(),
        };
        let response = self
            .http()
            .post(self.url(&paths::public_share_unlock(token)))
            .json(&request)
            .send()
            .await?;
        decode(response).await
    }

    pub async fn shared_folder(
        &self,
        token: &str,
        parent: NodeId,
        access: Option<&str>,
    ) -> Result<Vec<SharedNode>, ApiError> {
        let query = SharedFolderQuery { parent_id: parent };
        let request = self
            .http()
            .get(self.url(&paths::public_share_nodes(token)))
            .query(&query);
        decode(with_access(request, access).send().await?).await
    }

    pub fn shared_file_url(&self, token: &str, id: NodeId, access: Option<&str>) -> String {
        with_query(
            self.url(&paths::public_share_file_content(token, id)),
            &[(paths::SHARE_ACCESS_PARAM, access.map(str::to_owned))],
        )
    }

    pub fn shared_archive_url(
        &self,
        token: &str,
        folder: Option<NodeId>,
        access: Option<&str>,
    ) -> String {
        with_query(
            self.url(&paths::public_share_archive(token)),
            &[
                (
                    paths::SHARE_FOLDER_PARAM,
                    folder.map(|folder| folder.to_string()),
                ),
                (paths::SHARE_ACCESS_PARAM, access.map(str::to_owned)),
            ],
        )
    }
}

fn with_query(url: String, params: &[(&str, Option<String>)]) -> String {
    let query = params
        .iter()
        .filter_map(|(name, value)| value.as_ref().map(|value| format!("{name}={value}")))
        .collect::<Vec<_>>()
        .join("&");
    if query.is_empty() {
        url
    } else {
        format!("{url}?{query}")
    }
}

fn with_access(request: RequestBuilder, access: Option<&str>) -> RequestBuilder {
    match access {
        Some(access) => request.header(paths::SHARE_ACCESS, access),
        None => request,
    }
}

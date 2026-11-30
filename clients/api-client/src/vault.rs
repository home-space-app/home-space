use protocol::{
    AddUnlocker, ChangeFolderPassword, ErrorCode, NodeId, ProtectFolder, ProtectedFolder,
    RotateVault, Vault, VaultUnlocker, paths,
};
use uuid::Uuid;

use crate::{ApiError, Client, client::expect_success};

impl Client {
    pub async fn vault(&self) -> Result<Option<Vault>, ApiError> {
        match self
            .send_json(|| {
                self.http()
                    .get(self.url(paths::VAULT))
                    .query(&[("devices", "true")])
            })
            .await
        {
            Err(ApiError::Api {
                code: ErrorCode::NotFound,
                ..
            }) => Ok(None),
            found => found.map(Some),
        }
    }

    pub async fn add_unlocker(&self, request: &AddUnlocker) -> Result<VaultUnlocker, ApiError> {
        self.send_json(|| {
            self.http()
                .post(self.url(paths::VAULT_UNLOCKERS))
                .json(request)
        })
        .await
    }

    pub async fn remove_unlocker(&self, id: Uuid) -> Result<(), ApiError> {
        let response = self
            .send(|| self.http().delete(self.url(&paths::vault_unlocker(id))))
            .await?;
        expect_success(response).await
    }

    pub async fn rotate_vault(&self, request: &RotateVault) -> Result<Vault, ApiError> {
        self.send_json(|| {
            self.http()
                .post(self.url(paths::VAULT_ROTATE))
                .json(request)
        })
        .await
    }

    pub async fn protected_folders(&self) -> Result<Vec<ProtectedFolder>, ApiError> {
        self.send_json(|| self.http().get(self.url(paths::PROTECTED)))
            .await
    }

    pub async fn protect_folder(
        &self,
        request: &ProtectFolder,
    ) -> Result<ProtectedFolder, ApiError> {
        self.send_json(|| self.http().post(self.url(paths::PROTECTED)).json(request))
            .await
    }

    pub async fn finish_protection(&self, id: NodeId) -> Result<ProtectedFolder, ApiError> {
        self.send_json(|| self.http().post(self.url(&paths::protected_finish(id))))
            .await
    }

    pub async fn unprotect_folder(&self, id: NodeId) -> Result<ProtectedFolder, ApiError> {
        self.send_json(|| self.http().post(self.url(&paths::protected_unprotect(id))))
            .await
    }

    pub async fn remove_protection(&self, id: NodeId) -> Result<(), ApiError> {
        let response = self
            .send(|| self.http().delete(self.url(&paths::protected_folder(id))))
            .await?;
        expect_success(response).await
    }

    pub async fn change_folder_password(
        &self,
        id: NodeId,
        request: &ChangeFolderPassword,
    ) -> Result<ProtectedFolder, ApiError> {
        self.send_json(|| {
            self.http()
                .post(self.url(&paths::protected_password(id)))
                .json(request)
        })
        .await
    }
}

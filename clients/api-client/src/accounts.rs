use protocol::{Account, AccountDevice, CreateAccount, SetPassword, UpdateAccount, UserId, paths};

use crate::{ApiError, Client, client::expect_success};

impl Client {
    pub async fn accounts(&self) -> Result<Vec<Account>, ApiError> {
        self.send_json(|| self.http().get(self.url(paths::ADMIN_USERS)))
            .await
    }

    pub async fn account(&self, id: UserId) -> Result<Account, ApiError> {
        self.send_json(|| self.http().get(self.url(&paths::admin_user(id))))
            .await
    }

    pub async fn create_account(&self, request: &CreateAccount) -> Result<Account, ApiError> {
        self.send_json(|| self.http().post(self.url(paths::ADMIN_USERS)).json(request))
            .await
    }

    pub async fn update_account(
        &self,
        id: UserId,
        request: &UpdateAccount,
    ) -> Result<Account, ApiError> {
        self.send_json(|| {
            self.http()
                .patch(self.url(&paths::admin_user(id)))
                .json(request)
        })
        .await
    }

    pub async fn set_account_password(&self, id: UserId, password: &str) -> Result<(), ApiError> {
        let request = SetPassword {
            password: password.to_owned(),
        };
        let response = self
            .send(|| {
                self.http()
                    .put(self.url(&paths::admin_user_password(id)))
                    .json(&request)
            })
            .await?;
        expect_success(response).await
    }

    pub async fn account_devices(&self, id: UserId) -> Result<Vec<AccountDevice>, ApiError> {
        self.send_json(|| self.http().get(self.url(&paths::admin_user_devices(id))))
            .await
    }

    pub async fn delete_account(&self, id: UserId) -> Result<Account, ApiError> {
        self.send_json(|| self.http().delete(self.url(&paths::admin_user(id))))
            .await
    }

    pub async fn cancel_account_deletion(&self, id: UserId) -> Result<Account, ApiError> {
        self.send_json(|| {
            self.http()
                .delete(self.url(&paths::admin_user_deletion(id)))
        })
        .await
    }
}

use time::{Duration, OffsetDateTime};

use auth::AuthService;
use db::{
    Account, DatabaseInfo, Db, DbError, Device, PasswordSet, TenantId, User, UserId, UserStorage,
};
use protocol::{CreateAccount, Me, SecondFactors, UpdateAccount, UserRef};

use crate::AccountError;

#[derive(Clone, Debug)]
pub struct AccountService {
    db: Db,
    auth: AuthService,
    deletion_delay: Duration,
}

#[derive(Clone, Debug)]
pub struct StorageReport {
    pub users: Vec<UserStorage>,
    pub database: DatabaseInfo,
}

impl AccountService {
    pub fn new(db: Db, auth: AuthService, deletion_delay: Duration) -> Self {
        Self {
            db,
            auth,
            deletion_delay,
        }
    }

    fn tenant(&self) -> TenantId {
        self.auth.tenant()
    }

    async fn caller(&self, user: UserId) -> Result<User, AccountError> {
        self.db
            .find_user(user)
            .await?
            .filter(|found| found.tenant_id == self.tenant())
            .ok_or(AccountError::Unauthorized)
    }

    pub async fn require_admin(&self, user: UserId) -> Result<(), AccountError> {
        if self.caller(user).await?.is_admin {
            Ok(())
        } else {
            Err(AccountError::Forbidden)
        }
    }

    pub async fn me(&self, user: UserId) -> Result<Me, AccountError> {
        let found = self.caller(user).await?;
        let folders = self.db.special_folders(user).await?;
        let factors = self.db.second_factors(user).await?;
        Ok(Me {
            id: found.id,
            username: found.username,
            lost_and_found_id: folders.lost_and_found_id,
            is_admin: found.is_admin,
            external: found.external,
            second_factors: SecondFactors {
                totp: factors.totp,
                webauthn: u32::try_from(factors.webauthn).unwrap_or(0),
                recovery_codes_left: u32::try_from(factors.recovery_codes_left).unwrap_or(0),
            },
        })
    }

    pub async fn others(&self, user: UserId) -> Result<Vec<UserRef>, AccountError> {
        let users = self.db.list_users(self.tenant()).await?;
        Ok(users
            .into_iter()
            .filter(|other| other.id != user)
            .map(|other| UserRef {
                id: other.id,
                username: other.username,
            })
            .collect())
    }

    pub async fn usage(&self, user: UserId) -> Result<db::StorageUsage, AccountError> {
        Ok(self.db.storage_usage(user).await?)
    }

    pub async fn accounts(&self) -> Result<Vec<Account>, AccountError> {
        Ok(self.db.accounts(self.tenant()).await?)
    }

    pub async fn account(&self, id: UserId) -> Result<Account, AccountError> {
        Ok(self.db.account(self.tenant(), id).await?)
    }

    pub async fn create(&self, request: &CreateAccount) -> Result<Account, AccountError> {
        let user = self
            .auth
            .create_user(request.username.trim(), &request.password)
            .await?;
        if request.is_admin {
            self.db.set_admin(user.id, true).await?;
        }
        if request.quota_bytes.is_some() {
            self.db
                .set_quota(user.id, quota(request.quota_bytes))
                .await?;
        }
        self.account(user.id).await
    }

    pub async fn update(
        &self,
        admin: UserId,
        id: UserId,
        request: &UpdateAccount,
    ) -> Result<Account, AccountError> {
        if id == admin && request.is_admin == Some(false) {
            return Err(AccountError::NotYourself { field: "/is_admin" });
        }
        if id == admin && request.disabled == Some(true) {
            return Err(AccountError::NotYourself { field: "/disabled" });
        }
        self.account(id).await?;
        if let Some(is_admin) = request.is_admin {
            self.db.set_admin(id, is_admin).await?;
        }
        if !request.quota_bytes.is_keep() {
            let bytes = request.quota_bytes.value().copied();
            self.db.set_quota(id, quota(bytes)).await?;
        }
        if let Some(disabled) = request.disabled {
            self.db
                .set_disabled(id, disabled)
                .await
                .map_err(|err| match err {
                    DbError::Conflict => AccountError::MarkedForDeletion,
                    other => other.into(),
                })?;
            if disabled {
                self.auth.sessions_ended(id);
            }
        }
        self.account(id).await
    }

    pub async fn set_password(
        &self,
        id: UserId,
        password: &str,
    ) -> Result<PasswordSet, AccountError> {
        self.account(id).await?;
        Ok(self.auth.set_password(id, password).await?)
    }

    pub async fn devices(&self, id: UserId) -> Result<Vec<Device>, AccountError> {
        self.account(id).await?;
        Ok(self.db.devices(id).await?)
    }

    pub async fn schedule_deletion(
        &self,
        admin: UserId,
        id: UserId,
    ) -> Result<Account, AccountError> {
        if id == admin {
            return Err(AccountError::NotYourself { field: "" });
        }
        self.account(id).await?;
        let delete_at = OffsetDateTime::now_utc().saturating_add(self.deletion_delay);
        self.db.mark_for_deletion(id, delete_at).await?;
        self.auth.sessions_ended(id);
        self.account(id).await
    }

    pub async fn cancel_deletion(&self, id: UserId) -> Result<Account, AccountError> {
        self.account(id).await?;
        self.db.cancel_deletion(id).await?;
        self.account(id).await
    }

    pub async fn storage_report(&self) -> Result<StorageReport, AccountError> {
        Ok(StorageReport {
            users: self.db.storage_by_user(self.tenant()).await?,
            database: self.db.database_info().await?,
        })
    }
}

fn quota(bytes: Option<u64>) -> Option<i64> {
    bytes.map(|bytes| i64::try_from(bytes).unwrap_or(i64::MAX))
}

use db::{Db, DbError, SealedSecrets, SealedTotp, TenantId, UserId};

use crate::{AuthError, SecretBox};

#[derive(Debug, thiserror::Error)]
pub enum SecretsKeyError {
    #[error("this tenant's secrets are sealed with a secrets key, and none is set")]
    Missing,
    #[error("the secrets key set is not the one this tenant's secrets are sealed with")]
    Wrong,
    #[error("{0} opens with none of the secrets keys given")]
    Unopened(String),
    #[error(transparent)]
    Auth(#[from] AuthError),
    #[error(transparent)]
    Db(#[from] DbError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCheck {
    Matches,
    Recorded,
    Unused,
}

pub async fn check(
    db: &Db,
    tenant: TenantId,
    key: Option<&SecretBox>,
) -> Result<KeyCheck, SecretsKeyError> {
    if let Some(stored) = db.secrets_key_check(tenant).await? {
        let key = key.ok_or(SecretsKeyError::Missing)?;
        return if key.opens_check(tenant, &stored) {
            Ok(KeyCheck::Matches)
        } else {
            Err(SecretsKeyError::Wrong)
        };
    }
    let sealed = db.sealed_secrets(tenant).await?;
    let Some(key) = key else {
        return if sealed.is_empty() {
            Ok(KeyCheck::Unused)
        } else {
            Err(SecretsKeyError::Missing)
        };
    };
    if reseal(tenant, &sealed, std::slice::from_ref(key), key).is_err() {
        return Err(SecretsKeyError::Wrong);
    }
    db.record_secrets_key_check(tenant, &key.seal_check(tenant)?)
        .await?;
    Ok(KeyCheck::Recorded)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Rotated {
        authenticator_apps: usize,
        sessions_ended: u64,
    },
    AlreadyDone,
}

pub async fn rotate(
    db: &Db,
    tenant: TenantId,
    current: &[SecretBox],
    new: &SecretBox,
) -> Result<Rotation, SecretsKeyError> {
    let rotation = db.begin_secrets_rotation(tenant).await?;
    if let Some(stored) = &rotation.check {
        if new.opens_check(tenant, stored) {
            return Ok(Rotation::AlreadyDone);
        }
        if !current.iter().any(|key| key.opens_check(tenant, stored)) {
            return Err(if current.is_empty() {
                SecretsKeyError::Missing
            } else {
                SecretsKeyError::Wrong
            });
        }
    }
    let resealed = reseal(tenant, &rotation.sealed, current, new)?;
    let check = new.seal_check(tenant)?;
    let authenticator_apps = resealed.totp.len();
    let sessions_ended = rotation.finish(&check, &resealed).await?;
    Ok(Rotation::Rotated {
        authenticator_apps,
        sessions_ended,
    })
}

fn reseal(
    tenant: TenantId,
    sealed: &SealedSecrets,
    current: &[SecretBox],
    new: &SecretBox,
) -> Result<SealedSecrets, SecretsKeyError> {
    let again = |user: UserId, sealed: &[u8], what: &dyn Fn() -> String| {
        let plain = current
            .iter()
            .find_map(|key| key.open(tenant, user, sealed).ok())
            .ok_or_else(|| SecretsKeyError::Unopened(what()))?;
        Ok::<_, SecretsKeyError>(new.seal(tenant, user, &plain)?)
    };
    let totp = sealed
        .totp
        .iter()
        .map(|row| {
            let what = || format!("the authenticator app of user {}", row.user);
            Ok(SealedTotp {
                user: row.user,
                sealed: again(row.user, &row.sealed, &what)?,
            })
        })
        .collect::<Result<_, SecretsKeyError>>()?;
    Ok(SealedSecrets { totp })
}

#[cfg(test)]
mod tests;

use db::{Db, DbError, PasswordSet, TenantId, User, UserId};

use crate::{AuthError, password};

pub async fn create_user(
    db: &Db,
    tenant: TenantId,
    username: &str,
    password: &str,
) -> Result<User, AuthError> {
    check_username(username)?;
    let hashed = hash_new(password).await?;
    insert_user(db, tenant, username, &hashed).await
}

pub async fn set_password(db: &Db, user: UserId, password: &str) -> Result<PasswordSet, AuthError> {
    let hashed = hash_new(password).await?;
    Ok(db.set_password_hash(user, &hashed).await?)
}

pub(crate) fn check_username(username: &str) -> Result<(), AuthError> {
    match protocol::rules::username_problem(username) {
        Some(problem) => Err(AuthError::InvalidInput(problem)),
        None => Ok(()),
    }
}

pub(crate) async fn insert_user(
    db: &Db,
    tenant: TenantId,
    username: &str,
    password_hash: &str,
) -> Result<User, AuthError> {
    db.create_user(tenant, username, password_hash)
        .await
        .map_err(|err| match err {
            DbError::Conflict => AuthError::UsernameTaken,
            other => other.into(),
        })
}

async fn hash_new(password: &str) -> Result<String, AuthError> {
    password::check_new(password)?;
    let password = password.to_owned();
    tokio::task::spawn_blocking(move || password::hash(&password)).await?
}

#[cfg(test)]
mod tests;

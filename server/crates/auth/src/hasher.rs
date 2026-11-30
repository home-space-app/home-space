use std::{sync::Arc, thread::available_parallelism, time::Duration};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{AuthError, password};

const FALLBACK_HASHING_SLOTS: usize = 2;
const HASHING_WAIT: Duration = Duration::from_secs(5);
const DUMMY_PASSWORD: &str = "dummy-password-for-timing";

#[derive(Clone, Debug)]
pub(crate) struct PasswordHasher {
    pub(crate) slots: Arc<Semaphore>,
    dummy_hash: String,
}

impl PasswordHasher {
    pub(crate) fn new() -> Result<Self, AuthError> {
        Ok(Self {
            slots: Arc::new(Semaphore::new(
                available_parallelism().map_or(FALLBACK_HASHING_SLOTS, usize::from),
            )),
            dummy_hash: password::hash(DUMMY_PASSWORD)?,
        })
    }

    pub(crate) async fn hash_new(&self, password: &str) -> Result<String, AuthError> {
        password::check_new(password)?;
        self.hash(password).await
    }

    pub(crate) async fn hash(&self, password: &str) -> Result<String, AuthError> {
        let turn = self.turn().await?;
        let password = password.to_owned();
        tokio::task::spawn_blocking(move || {
            let _turn = turn;
            password::hash(&password)
        })
        .await?
    }

    pub(crate) async fn verify(&self, password: &str, hash: String) -> Result<bool, AuthError> {
        let turn = self.turn().await?;
        let password = password.to_owned();
        let verified = tokio::task::spawn_blocking(move || {
            let _turn = turn;
            password::verify(&password, &hash)
        })
        .await?;
        Ok(verified)
    }

    pub(crate) async fn verify_or_pretend(
        &self,
        password: &str,
        hash: Option<String>,
    ) -> Result<bool, AuthError> {
        let real = hash.is_some();
        let hash = hash.unwrap_or_else(|| self.dummy_hash.clone());
        Ok(self.verify(password, hash).await? && real)
    }

    async fn turn(&self) -> Result<OwnedSemaphorePermit, AuthError> {
        turn(&self.slots, HASHING_WAIT).await
    }
}

pub(crate) async fn turn(
    slots: &Arc<Semaphore>,
    wait: Duration,
) -> Result<OwnedSemaphorePermit, AuthError> {
    match tokio::time::timeout(wait, Arc::clone(slots).acquire_owned()).await {
        Ok(Ok(turn)) => Ok(turn),
        _ => Err(AuthError::Busy {
            retry_after: wait.as_secs().max(1),
        }),
    }
}

use std::net::{IpAddr, Ipv6Addr};

use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use db::{Db, TenantId};

use crate::AuthError;

pub const LOGIN_ATTEMPTS_MEMORY: Duration = Duration::days(1);
pub(crate) const FREE_LOGIN_FAILURES: u32 = 3;
pub(crate) const FIRST_LOGIN_BLOCK: Duration = Duration::seconds(30);
pub(crate) const MAX_LOGIN_BLOCK: Duration = Duration::hours(24);
const ANY_USERNAME: &str = "";
pub(crate) const FREE_ADDRESS_FAILURES: u32 = 20;
pub(crate) const MAX_ADDRESS_BLOCK: Duration = Duration::minutes(15);
const ADDRESS_ATTEMPTS_MEMORY: Duration = Duration::hours(1);
const SIGN_IN_STARTS: &str = "sign-in-starts";
pub(crate) const FREE_SIGN_IN_STARTS: u32 = 30;
const SIGN_IN_STARTS_MEMORY: Duration = Duration::minutes(10);
const MAX_SIGN_IN_STARTS_BLOCK: Duration = Duration::minutes(15);
const IPV6_NETWORK_BITS: u32 = 64;

#[derive(Clone, Debug)]
pub(crate) struct Counter {
    tenant: TenantId,
    key: String,
    source: String,
    scope: Scope,
}

#[derive(Clone, Copy, Debug)]
enum Scope {
    Key,
    Address,
    Starts,
}

impl Counter {
    pub(crate) fn key(tenant: TenantId, key: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            tenant,
            key: key.into(),
            source: source.into(),
            scope: Scope::Key,
        }
    }

    pub(crate) fn address(source: impl Into<String>) -> Self {
        Self {
            tenant: TenantId::SHARED,
            key: ANY_USERNAME.to_owned(),
            source: source.into(),
            scope: Scope::Address,
        }
    }

    pub(crate) fn sign_in_starts(source: impl Into<String>) -> Self {
        Self {
            tenant: TenantId::SHARED,
            key: SIGN_IN_STARTS.to_owned(),
            source: source.into(),
            scope: Scope::Starts,
        }
    }

    fn memory(&self) -> Duration {
        match self.scope {
            Scope::Key => LOGIN_ATTEMPTS_MEMORY,
            Scope::Address => ADDRESS_ATTEMPTS_MEMORY,
            Scope::Starts => SIGN_IN_STARTS_MEMORY,
        }
    }

    fn block(&self) -> fn(u32) -> Option<Duration> {
        match self.scope {
            Scope::Key => login_block,
            Scope::Address => address_block,
            Scope::Starts => sign_in_starts_block,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct LoginThrottle {
    db: Db,
}

impl LoginThrottle {
    pub(crate) fn new(db: Db) -> Self {
        Self { db }
    }

    pub(crate) async fn admit(&self, counters: Vec<Counter>) -> Result<Attempt, AuthError> {
        let mut admitted = Attempt {
            db: self.db.clone(),
            counters: Vec::with_capacity(counters.len()),
        };
        for counter in counters {
            let begun = self
                .db
                .begin_login_attempt(
                    counter.tenant,
                    &counter.key,
                    &counter.source,
                    counter.memory(),
                    counter.block(),
                )
                .await?;
            match begun {
                Ok(()) => admitted.counters.push(counter),
                Err(until) => {
                    admitted.take_back().await?;
                    return Err(too_many_attempts(until));
                }
            }
        }
        Ok(admitted)
    }
}

#[derive(Debug)]
#[must_use = "an admitted attempt is settled with how the password check went"]
pub(crate) struct Attempt {
    db: Db,
    counters: Vec<Counter>,
}

impl Attempt {
    pub(crate) async fn settle<T>(
        self,
        outcome: Result<T, AuthError>,
        is_wrong: impl Fn(&AuthError) -> bool,
    ) -> Result<T, AuthError> {
        match &outcome {
            Ok(_) => self.succeeded().await?,
            Err(err) if is_wrong(err) => {}
            Err(_) => self.take_back().await?,
        }
        outcome
    }

    pub(crate) fn keep(self) {}

    async fn succeeded(&self) -> Result<(), AuthError> {
        for counter in &self.counters {
            match counter.scope {
                Scope::Key => {
                    self.db
                        .clear_login_attempts(counter.tenant, &counter.key, &counter.source)
                        .await?;
                }
                Scope::Address => self.take_back_one(counter).await?,
                Scope::Starts => {}
            }
        }
        Ok(())
    }

    async fn take_back(&self) -> Result<(), AuthError> {
        for counter in &self.counters {
            self.take_back_one(counter).await?;
        }
        Ok(())
    }

    async fn take_back_one(&self, counter: &Counter) -> Result<(), AuthError> {
        self.db
            .take_back_login_attempt(
                counter.tenant,
                &counter.key,
                &counter.source,
                counter.block(),
            )
            .await?;
        Ok(())
    }
}

fn too_many_attempts(until: OffsetDateTime) -> AuthError {
    let wait = until - OffsetDateTime::now_utc();
    AuthError::TooManyAttempts {
        retry_after: wait.whole_seconds().max(0).unsigned_abs() + 1,
    }
}

pub(crate) fn login_block(failures: u32) -> Option<Duration> {
    doubling_block(failures, FREE_LOGIN_FAILURES, MAX_LOGIN_BLOCK)
}

pub(crate) fn address_block(failures: u32) -> Option<Duration> {
    doubling_block(failures, FREE_ADDRESS_FAILURES, MAX_ADDRESS_BLOCK)
}

pub(crate) fn sign_in_starts_block(starts: u32) -> Option<Duration> {
    doubling_block(starts, FREE_SIGN_IN_STARTS, MAX_SIGN_IN_STARTS_BLOCK)
}

fn doubling_block(failures: u32, free: u32, longest: Duration) -> Option<Duration> {
    let doublings = failures.checked_sub(free)?;
    let factor = 1i32.checked_shl(doublings).filter(|factor| *factor > 0);
    let wait = factor
        .and_then(|factor| FIRST_LOGIN_BLOCK.checked_mul(factor))
        .unwrap_or(longest);
    Some(wait.min(longest))
}

pub(crate) fn session_source(session_id: Uuid) -> String {
    format!("session:{session_id}")
}

pub(crate) fn device_source(device_id: Uuid) -> String {
    format!("device:{device_id}")
}

pub(crate) fn attempt_source(address: IpAddr) -> String {
    match address.to_canonical() {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            let network = u128::from(v6) & (u128::MAX << (u128::BITS - IPV6_NETWORK_BITS));
            format!("{}/{IPV6_NETWORK_BITS}", Ipv6Addr::from(network))
        }
    }
}

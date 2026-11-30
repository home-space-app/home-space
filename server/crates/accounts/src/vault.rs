use auth::AuthService;
use db::{Db, NodeId, StoredKdf, UserId};
use events::{DomainEvent, Events};
use protocol::{PasswordKdf, ProtectionState, WRAPPED_LEN, encoding::Base64Url};

use crate::AccountError;

mod password;
mod protect;
mod unlockers;

#[derive(Clone, Debug)]
pub struct VaultService {
    db: Db,
    auth: AuthService,
    events: Events,
}

impl VaultService {
    pub fn new(db: Db, auth: AuthService, events: Events) -> Self {
        Self { db, auth, events }
    }

    async fn changed(&self, user: UserId, node: NodeId, state: Option<ProtectionState>) {
        self.events
            .publish_one(DomainEvent::ProtectionChanged {
                owner: user,
                node,
                state,
            })
            .await;
    }
}

fn check_wrapped(field: &'static str, wrapped: &Base64Url) -> Result<(), AccountError> {
    if wrapped.len() == WRAPPED_LEN {
        Ok(())
    } else {
        Err(AccountError::invalid(
            field,
            "A wrapped key must be 73 bytes.",
        ))
    }
}

fn check_kdf(field: &'static str, kdf: &PasswordKdf) -> Result<StoredKdf, AccountError> {
    let invalid = || {
        AccountError::invalid(
            field,
            "The password's parameters are out of bounds: a 16-byte salt, 19 to 256 MiB, 2 to \
             10 passes and 1 to 4 lanes.",
        )
    };
    if !kdf.is_valid() {
        return Err(invalid());
    }
    let count = |value: u32| i32::try_from(value).map_err(|_| invalid());
    Ok(StoredKdf {
        salt: kdf.salt.as_bytes().to_vec(),
        memory_kib: count(kdf.memory_kib)?,
        iterations: count(kdf.iterations)?,
        parallelism: count(kdf.parallelism)?,
    })
}

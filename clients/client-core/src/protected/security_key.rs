use protocol::{
    AddUnlocker, FolderLock, NodeId, ProtectFolder, ProtectedFolder, RewrappedFolder,
    RewrappedUnlocker, RotateVault, UnlockerKind, UserId, Vault, VaultUnlocker,
    encoding::Base64Url,
};
use uuid::Uuid;
use vault_core::{
    Authenticator, CredentialRef, FolderKeys, FolderSecret, PrfOutput, RecoveryKey, VaultKey,
    vault::{self, Unlocker},
};

use super::ProtectedError;

const FIRST_EPOCH: i32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderKey {
    pub id: Uuid,
    pub name: String,
    pub credential_id: Vec<u8>,
    pub rp_id: String,
    pub on_device: bool,
    prf_salt: [u8; 32],
    wrapped_vault_key: Vec<u8>,
}

impl FolderKey {
    pub fn from_unlocker(unlocker: &VaultUnlocker) -> Option<Self> {
        let rp_id = match unlocker.kind {
            UnlockerKind::SecurityKey => unlocker.rp_id.clone()?,
            UnlockerKind::Device => String::new(),
            UnlockerKind::Recovery => return None,
        };
        Some(Self {
            id: unlocker.id,
            name: unlocker.name.clone().unwrap_or_default(),
            credential_id: unlocker.credential_id.as_ref()?.as_bytes().to_vec(),
            rp_id,
            on_device: unlocker.kind == UnlockerKind::Device,
            prf_salt: unlocker.prf_salt.as_ref()?.as_bytes().try_into().ok()?,
            wrapped_vault_key: unlocker.wrapped_vault_key.as_bytes().to_vec(),
        })
    }

    pub fn credential(&self) -> CredentialRef<'_> {
        CredentialRef {
            credential_id: &self.credential_id,
            rp_id: &self.rp_id,
        }
    }
}

pub fn folder_keys(vault: &Vault) -> Vec<FolderKey> {
    vault
        .unlockers
        .iter()
        .filter_map(FolderKey::from_unlocker)
        .filter(|key| !key.on_device)
        .collect()
}

pub fn device_keys(vault: &Vault) -> Vec<FolderKey> {
    vault
        .unlockers
        .iter()
        .filter_map(FolderKey::from_unlocker)
        .filter(|key| key.on_device)
        .collect()
}

pub fn recovery_unlocker(vault: &Vault) -> Option<&VaultUnlocker> {
    vault
        .unlockers
        .iter()
        .find(|unlocker| unlocker.kind == UnlockerKind::Recovery)
}

pub enum VaultProof<'a, A> {
    Key { auth: &'a mut A, key: &'a FolderKey },
    RecoveryKey(&'a str),
}

struct NoKey;

#[derive(Debug, thiserror::Error)]
#[error("no security key")]
struct NoKeyError;

impl Authenticator for NoKey {
    fn prf(&mut self, _: CredentialRef<'_>, _: &[u8; 32]) -> vault_core::Result<PrfOutput> {
        Err(vault_core::Error::Authenticator(Box::new(NoKeyError)))
    }
}

pub fn with_vault<A: Authenticator, T>(
    vault: &Vault,
    user: UserId,
    proof: VaultProof<'_, A>,
    action: impl FnOnce(&VaultKey) -> Result<T, ProtectedError>,
) -> Result<T, ProtectedError> {
    let mut result = None;
    let opened = match proof {
        VaultProof::Key { auth, key } => vault::with_vault_key(
            auth,
            &user.0,
            Unlocker::SecurityKey {
                credential: key.credential(),
                prf_salt: &key.prf_salt,
                wrapped_vault_key: &key.wrapped_vault_key,
            },
            |vault_key| {
                result = Some(action(vault_key));
                Ok(())
            },
        )
        .map_err(|error| wrong(error, ProtectedError::KeyDoesNotOpen)),
        VaultProof::RecoveryKey(text) => {
            let unlocker = recovery_unlocker(vault).ok_or(ProtectedError::NoRecoveryKey)?;
            let key = RecoveryKey::parse(text).map_err(|_| ProtectedError::WrongRecoveryKey)?;
            vault::with_vault_key(
                &mut NoKey,
                &user.0,
                Unlocker::Recovery {
                    key: &key,
                    wrapped_vault_key: unlocker.wrapped_vault_key.as_bytes(),
                },
                |vault_key| {
                    result = Some(action(vault_key));
                    Ok(())
                },
            )
            .map_err(|error| wrong(error, ProtectedError::WrongRecoveryKey))
        }
    };
    opened?;
    result.unwrap_or(Err(ProtectedError::KeyDoesNotOpen))
}

pub fn enable_folder_key(
    auth: &mut impl Authenticator,
    vault: Option<(&Vault, &VaultKey)>,
    user: UserId,
    name: &str,
    credential_id: &[u8],
    rp_id: &str,
) -> Result<AddUnlocker, ProtectedError> {
    let new;
    let (vault_key, epoch) = match vault {
        Some((vault, key)) => (key, vault.epoch),
        None => {
            new = VaultKey::generate();
            (&new, FIRST_EPOCH)
        }
    };
    let credential = CredentialRef {
        credential_id,
        rp_id,
    };
    let enabled = vault::enable_security_key(auth, credential, &user.0, vault_key)?;
    Ok(AddUnlocker {
        kind: UnlockerKind::SecurityKey,
        name: Some(name.trim().to_owned()),
        credential_id: Some(Base64Url::from(credential_id.to_vec())),
        rp_id: Some(rp_id.to_owned()),
        prf_salt: Some(Base64Url::from(enabled.prf_salt.to_vec())),
        wrapped_vault_key: Base64Url::from(enabled.wrapped_vault_key),
        epoch,
    })
}

pub fn enable_device_key(
    auth: &mut impl Authenticator,
    vault: &Vault,
    vault_key: &VaultKey,
    user: UserId,
    name: &str,
    credential_id: &[u8],
) -> Result<AddUnlocker, ProtectedError> {
    let credential = CredentialRef {
        credential_id,
        rp_id: "",
    };
    let enabled = vault::enable_security_key(auth, credential, &user.0, vault_key)?;
    Ok(AddUnlocker {
        kind: UnlockerKind::Device,
        name: Some(name.trim().to_owned()),
        credential_id: Some(Base64Url::from(credential_id.to_vec())),
        rp_id: None,
        prf_salt: Some(Base64Url::from(enabled.prf_salt.to_vec())),
        wrapped_vault_key: Base64Url::from(enabled.wrapped_vault_key),
        epoch: vault.epoch,
    })
}

pub fn new_vault_recovery_key(
    vault: &Vault,
    vault_key: &VaultKey,
    user: UserId,
) -> Result<(AddUnlocker, RecoveryKey), ProtectedError> {
    let key = RecoveryKey::generate();
    let wrapped = vault::wrap_for_recovery(&key, &user.0, vault_key)?;
    let request = AddUnlocker {
        kind: UnlockerKind::Recovery,
        name: None,
        credential_id: None,
        rp_id: None,
        prf_salt: None,
        wrapped_vault_key: Base64Url::from(wrapped),
        epoch: vault.epoch,
    };
    Ok((request, key))
}

pub fn start_vault_with_recovery_key(
    user: UserId,
) -> Result<(Vault, VaultKey, AddUnlocker, RecoveryKey), ProtectedError> {
    let vault = Vault {
        epoch: FIRST_EPOCH,
        unlockers: Vec::new(),
    };
    let vault_key = VaultKey::generate();
    let (request, key) = new_vault_recovery_key(&vault, &vault_key, user)?;
    Ok((vault, vault_key, request, key))
}

pub fn protect_with_vault(
    vault: &Vault,
    vault_key: &VaultKey,
    folder: NodeId,
) -> Result<(ProtectFolder, FolderKeys), ProtectedError> {
    let secret = FolderSecret::generate();
    let keys = secret.keys()?;
    let request = ProtectFolder {
        node_id: folder,
        lock: FolderLock::SecurityKey,
        wrapped_secret: Base64Url::from(secret.wrap(vault_key, &folder.0)?),
        recipient: keys.recipient().to_string(),
        epoch: Some(vault.epoch),
        kdf: None,
        recovery_wrapped_secret: None,
    };
    Ok((request, keys))
}

pub fn open_with_vault(
    vault: &Vault,
    vault_key: &VaultKey,
    folder: &ProtectedFolder,
) -> Result<FolderKeys, ProtectedError> {
    if folder.lock != FolderLock::SecurityKey {
        return Err(ProtectedError::NotSecurityKey);
    }
    if folder.epoch.is_some_and(|epoch| epoch != vault.epoch) {
        return Err(ProtectedError::VaultChanged);
    }
    let keys = vault::open_folder(
        vault_key,
        vault::ProtectedFolder {
            node_id: &folder.node_id.0,
            wrapped_secret: folder.wrapped_secret.as_bytes(),
            recipient: &folder.recipient,
        },
    )?;
    Ok(keys)
}

#[derive(Debug)]
pub struct Rotation {
    pub request: RotateVault,
    pub recovery: Option<(AddUnlocker, RecoveryKey)>,
}

#[derive(Clone, Copy, Debug)]
pub enum RotationProof<'a> {
    Key(&'a FolderKey),
    RecoveryKey(&'a str),
}

pub fn rotate_vault(
    auth: &mut impl Authenticator,
    vault: &Vault,
    user: UserId,
    proof: RotationProof<'_>,
    folders: &[ProtectedFolder],
    remove: &[Uuid],
) -> Result<Rotation, ProtectedError> {
    let new = VaultKey::generate();
    let rewrap = |old: &VaultKey| -> Result<Vec<RewrappedFolder>, ProtectedError> {
        let mut rewrapped = Vec::new();
        for folder in folders
            .iter()
            .filter(|folder| folder.lock == FolderLock::SecurityKey)
        {
            if folder.epoch.is_some_and(|epoch| epoch != vault.epoch) {
                return Err(ProtectedError::VaultChanged);
            }
            let wrapped = vault::rewrap_folder_secret(
                old,
                &new,
                &folder.node_id.0,
                folder.wrapped_secret.as_bytes(),
            )?;
            rewrapped.push(RewrappedFolder {
                node_id: folder.node_id,
                wrapped_secret: Base64Url::from(wrapped),
            });
        }
        Ok(rewrapped)
    };
    let (rewrapped, typed) = match proof {
        RotationProof::Key(key) => {
            let proof = VaultProof::Key {
                auth: &mut *auth,
                key,
            };
            (with_vault(vault, user, proof, rewrap)?, None)
        }
        RotationProof::RecoveryKey(text) => {
            let proof = VaultProof::<NoKey>::RecoveryKey(text);
            (with_vault(vault, user, proof, rewrap)?, Some(text))
        }
    };

    let mut remove = remove.to_vec();
    for key in device_keys(vault) {
        if !remove.contains(&key.id) {
            remove.push(key.id);
        }
    }
    let mut unlockers = Vec::new();
    for key in folder_keys(vault)
        .iter()
        .filter(|key| !remove.contains(&key.id))
    {
        let enabled = vault::enable_security_key(auth, key.credential(), &user.0, &new)?;
        unlockers.push(RewrappedUnlocker {
            id: key.id,
            prf_salt: Some(Base64Url::from(enabled.prf_salt.to_vec())),
            wrapped_vault_key: Base64Url::from(enabled.wrapped_vault_key),
        });
    }
    let mut replaced = None;
    if let Some(unlocker) =
        recovery_unlocker(vault).filter(|unlocker| !remove.contains(&unlocker.id))
    {
        match typed {
            Some(text) => {
                let key = RecoveryKey::parse(text).map_err(|_| ProtectedError::WrongRecoveryKey)?;
                let wrapped = vault::wrap_for_recovery(&key, &user.0, &new)?;
                unlockers.push(RewrappedUnlocker {
                    id: unlocker.id,
                    prf_salt: None,
                    wrapped_vault_key: Base64Url::from(wrapped),
                });
            }
            None => {
                remove.push(unlocker.id);
                let next = Vault {
                    epoch: vault.epoch + 1,
                    unlockers: Vec::new(),
                };
                replaced = Some(new_vault_recovery_key(&next, &new, user)?);
            }
        }
    }
    Ok(Rotation {
        request: RotateVault {
            epoch: vault.epoch,
            unlockers,
            folders: rewrapped,
            remove,
        },
        recovery: replaced,
    })
}

fn wrong(error: vault_core::Error, wrong: ProtectedError) -> ProtectedError {
    match error {
        vault_core::Error::Unwrap => wrong,
        other => other.into(),
    }
}

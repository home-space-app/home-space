mod content;
mod names;
mod password;
mod security_key;
mod unlocked;

use protocol::{NodeId, ProtectedFolder};

pub use content::{ENCRYPTED_MIME, shown_mime};
pub use names::{UNREADABLE_NAME, open_listing, open_name, open_path, seal_name};
pub use password::{
    NewFolderPassword, NewPasswordFolder, PasswordProof, change_folder_password,
    protect_with_password, unlock_password_folder,
};
pub use security_key::{
    FolderKey, Rotation, RotationProof, VaultProof, device_keys, enable_device_key,
    enable_folder_key, folder_keys, new_vault_recovery_key, open_with_vault, protect_with_vault,
    recovery_unlocker, rotate_vault, start_vault_with_recovery_key, with_vault,
};
pub use unlocked::{AUTO_LOCK_AFTER, UnlockedFolders};

#[derive(Debug, thiserror::Error)]
pub enum ProtectedError {
    #[error("Wrong password.")]
    WrongPassword,
    #[error("This recovery key does not open the folder.")]
    WrongRecoveryKey,
    #[error("This folder is not protected with a password.")]
    NotPassword,
    #[error("This folder is not protected with a security key.")]
    NotSecurityKey,
    #[error("This security key does not open your folders.")]
    KeyDoesNotOpen,
    #[error("There is no recovery key for your encryption keys.")]
    NoRecoveryKey,
    #[error("Your encryption keys changed meanwhile. Try again.")]
    VaultChanged,
    #[error("{0}")]
    SecurityKey(String),
    #[error("The server lists password settings for this folder that this app does not accept.")]
    UnacceptedParameters,
    #[error(
        "The server lists a different key for this folder than its password opens. Nothing was uploaded to it."
    )]
    RecipientMismatch,
    #[error("{0}")]
    Name(String),
    #[error("The folder could not be opened: {0}")]
    Vault(vault_core::Error),
}

impl From<vault_core::Error> for ProtectedError {
    fn from(error: vault_core::Error) -> Self {
        match error {
            vault_core::Error::PasswordParams => Self::UnacceptedParameters,
            vault_core::Error::RecipientMismatch => Self::RecipientMismatch,
            vault_core::Error::Name(vault_core::NameProblem::TooLong) => Self::Name(format!(
                "The name is too long: at most {} characters.",
                vault_core::names::MAX_NAME_CHARS
            )),
            vault_core::Error::Name(vault_core::NameProblem::Empty) => {
                Self::Name("The name is empty.".to_owned())
            }
            vault_core::Error::Authenticator(source) => Self::SecurityKey(source.to_string()),
            other => Self::Vault(other),
        }
    }
}

pub fn enclosing(
    folders: &[ProtectedFolder],
    path: impl IntoIterator<Item = NodeId>,
) -> Option<&ProtectedFolder> {
    path.into_iter()
        .find_map(|id| folders.iter().find(|folder| folder.node_id == id))
}

#[cfg(test)]
mod tests;

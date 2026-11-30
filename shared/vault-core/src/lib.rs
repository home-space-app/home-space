pub mod authenticator;
pub mod content;
mod error;
pub mod folder;
pub mod kdf;
pub mod names;
pub mod password;
pub mod recovery;
mod secret;
pub mod vault;
#[cfg(test)]
mod vectors;
pub mod wrap;

pub use age::x25519::Recipient;
#[cfg(any(test, feature = "testing"))]
pub use authenticator::SoftAuthenticator;
pub use authenticator::{Authenticator, CredentialRef, PrfOutput};
pub use error::{ContentError, Error, Internal, NameProblem};
pub use folder::{FolderKeys, FolderSecret};
pub use kdf::Kek;
pub use names::NodeKind;
pub use password::{PasswordKdf, PasswordUnlock};
pub use recovery::RecoveryKey;
pub use vault::VaultKey;

pub type Result<T, E = Error> = std::result::Result<T, E>;

use std::fmt;

use crate::names::MAX_NAME_CHARS;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the key does not match or the wrapped value was changed")]
    Unwrap,
    #[error("unknown wrapped key format")]
    WrapFormat,
    #[error("invalid name: {0}")]
    Name(NameProblem),
    #[error("the sealed name does not open")]
    SealedName,
    #[error("this is not a valid recovery key")]
    RecoveryKey,
    #[error("security key: {0}")]
    Authenticator(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("the password parameters are out of bounds")]
    PasswordParams,
    #[error("the folder's public key does not match its secret")]
    RecipientMismatch,
    #[error("content: {0}")]
    Content(#[from] ContentError),
    #[error("internal: {0}")]
    Internal(Internal),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    TooLong,
    Unsealable,
}

impl fmt::Display for NameProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty"),
            Self::TooLong => write!(f, "longer than {MAX_NAME_CHARS} characters"),
            Self::Unsealable => f.write_str("cannot be sealed"),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ContentError {
    #[error("{0}")]
    Recipient(&'static str),
    #[error(transparent)]
    Encrypt(#[from] age::EncryptError),
    #[error(transparent)]
    Decrypt(#[from] age::DecryptError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Internal {
    KeyDerivation,
    KeyWrap,
    AgeIdentity,
}

impl fmt::Display for Internal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::KeyDerivation => "HKDF refused the output length",
            Self::KeyWrap => "a key could not be wrapped",
            Self::AgeIdentity => "a derived key is not an age identity",
        })
    }
}

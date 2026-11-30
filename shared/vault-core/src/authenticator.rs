use crate::Result;
use crate::secret::secret32;

#[cfg(any(test, feature = "testing"))]
pub use soft::{SoftAuthenticator, UnknownCredential};

secret32! {
    pub struct PrfOutput;
}

impl PrfOutput {
    pub fn new(bytes: [u8; 32]) -> Self {
        Self::from_bytes(bytes)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CredentialRef<'a> {
    pub credential_id: &'a [u8],
    pub rp_id: &'a str,
}

pub trait Authenticator {
    fn prf(&mut self, credential: CredentialRef<'_>, input: &[u8; 32]) -> Result<PrfOutput>;

    fn forget(&mut self) {}
}

#[cfg(any(test, feature = "testing"))]
mod soft {
    use std::collections::HashMap;

    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    use zeroize::Zeroizing;

    use super::{Authenticator, CredentialRef, PrfOutput};
    use crate::kdf::prf_salt_input;
    use crate::{Error, Result};

    const CREDENTIAL_ID_LEN: usize = 16;

    #[derive(Debug, thiserror::Error)]
    #[error("unknown credential")]
    pub struct UnknownCredential;

    struct Credential {
        rp_id: String,
        cred_random: Zeroizing<[u8; 32]>,
    }

    #[derive(Default)]
    pub struct SoftAuthenticator {
        credentials: HashMap<Vec<u8>, Credential>,
        pub touches: usize,
    }

    impl SoftAuthenticator {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn register(&mut self, rp_id: &str) -> Vec<u8> {
            let mut id = vec![0u8; CREDENTIAL_ID_LEN];
            rand::fill(id.as_mut_slice());
            let mut cred_random = Zeroizing::new([0u8; 32]);
            rand::fill(cred_random.as_mut());
            self.credentials.insert(
                id.clone(),
                Credential {
                    rp_id: rp_id.to_owned(),
                    cred_random,
                },
            );
            id
        }
    }

    impl Authenticator for SoftAuthenticator {
        fn prf(&mut self, credential: CredentialRef<'_>, input: &[u8; 32]) -> Result<PrfOutput> {
            self.touches += 1;
            let found = self
                .credentials
                .get(credential.credential_id)
                .filter(|found| found.rp_id == credential.rp_id)
                .ok_or_else(|| Error::Authenticator(Box::new(UnknownCredential)))?;
            let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(found.cred_random.as_slice())
                .map_err(|err| Error::Authenticator(Box::new(err)))?;
            mac.update(&prf_salt_input(input));
            Ok(PrfOutput::from_bytes(mac.finalize().into_bytes().into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_credential_and_input_give_the_same_secret() {
        let mut key = SoftAuthenticator::new();
        let id = key.register("files.example.org");
        let cred = CredentialRef {
            credential_id: &id,
            rp_id: "files.example.org",
        };
        let a = key.prf(cred, &[1; 32]).unwrap();
        let b = key.prf(cred, &[1; 32]).unwrap();
        let c = key.prf(cred, &[2; 32]).unwrap();
        assert_eq!(a.expose(), b.expose());
        assert_ne!(a.expose(), c.expose());
        assert_eq!(key.touches, 3);
        let other_rp = CredentialRef {
            credential_id: &id,
            rp_id: "other.example.org",
        };
        let err = key.prf(other_rp, &[1; 32]).unwrap_err();
        assert!(matches!(
            &err,
            crate::Error::Authenticator(source) if source.is::<UnknownCredential>()
        ));
        assert_eq!(err.to_string(), "security key: unknown credential");
    }
}

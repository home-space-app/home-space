use hkdf::Hkdf;
use sha2::{Digest, Sha256};

use crate::authenticator::PrfOutput;
use crate::recovery::RecoveryKey;
use crate::secret::secret32;
use crate::{Error, Internal, Result};

const WEBAUTHN_PRF_CONTEXT: &[u8] = b"WebAuthn PRF";
const VAULT_KEK_INFO: &[u8] = b"home-space vault kek v1";
const RECOVERY_KEK_INFO: &[u8] = b"home-space recovery kek v1";

secret32! {
    pub struct Kek;
}

pub fn prf_salt_input(input: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(WEBAUTHN_PRF_CONTEXT);
    hash.update([0u8]);
    hash.update(input);
    hash.finalize().into()
}

pub(crate) fn hkdf_into(ikm: &[u8], info: &[u8], out: &mut [u8]) -> Result<()> {
    Hkdf::<Sha256>::new(None, ikm)
        .expand(info, out)
        .map_err(|_| Error::Internal(Internal::KeyDerivation))
}

pub(crate) fn hkdf32(ikm: &[u8], info: &[u8]) -> Result<[u8; 32]> {
    let mut out = [0u8; 32];
    hkdf_into(ikm, info, &mut out)?;
    Ok(out)
}

impl Kek {
    pub fn from_prf(prf: &PrfOutput) -> Result<Self> {
        hkdf32(prf.expose(), VAULT_KEK_INFO).map(Self::from_bytes)
    }

    pub fn from_recovery(recovery: &RecoveryKey) -> Result<Self> {
        hkdf32(recovery.expose(), RECOVERY_KEK_INFO).map(Self::from_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prf_salt_transform_vector() {
        let expected = {
            let mut h = Sha256::new();
            h.update(b"WebAuthn PRF\0");
            h.finalize()
        };
        assert_eq!(prf_salt_input(b"").as_slice(), expected.as_slice());
        assert_ne!(prf_salt_input(b"a"), prf_salt_input(b"b"));
    }

    #[test]
    fn prf_kek_is_stable_and_distinct() {
        let a = Kek::from_prf(&PrfOutput::from_bytes([1; 32])).unwrap();
        let b = Kek::from_prf(&PrfOutput::from_bytes([1; 32])).unwrap();
        let c = Kek::from_prf(&PrfOutput::from_bytes([2; 32])).unwrap();
        assert_eq!(a.expose(), b.expose());
        assert_ne!(a.expose(), c.expose());
        assert_ne!(a.expose(), &[1; 32]);
    }
}

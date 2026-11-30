use super::*;

#[derive(Clone)]
pub struct Keys {
    pub(super) tenant: TenantId,
    pub(super) current: Vec<u8>,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keys")
            .field("tenant", &self.tenant)
            .finish_non_exhaustive()
    }
}

impl Keys {
    pub fn new(tenant: TenantId, current: Vec<u8>) -> Self {
        Self { tenant, current }
    }

    pub(super) fn is_own(&self, tid: i32) -> bool {
        tid == self.tenant.0
    }

    fn key_id(secret: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(&Sha256::digest(secret)[..KEY_ID_BYTES])
    }

    pub(super) fn header(&self) -> Header {
        Header {
            kid: Some(Self::key_id(&self.current)),
            ..Header::default()
        }
    }

    pub(super) fn secret_for(&self, token: &str) -> Result<&[u8], AuthError> {
        let kid = decode_header(token)
            .map_err(|_| AuthError::InvalidCredentials)?
            .kid;
        match kid {
            Some(kid) if kid != Self::key_id(&self.current) => Err(AuthError::InvalidCredentials),
            _ => Ok(&self.current),
        }
    }
}

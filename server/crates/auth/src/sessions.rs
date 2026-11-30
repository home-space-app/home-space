use time::{Duration, OffsetDateTime};
use tokio::sync::broadcast;
use uuid::Uuid;

use db::{Authentication, Confirmation, Db, LiveSession, NewDevice, TenantId, UserId};
use protocol::{DEVICE_SESSION_LABELS, DeviceInfo, TokenPair, rules::device_name};

use crate::{
    Access, AuthError, Grant,
    token::{Keys, decode_access, encode_access, hash_refresh_token, new_refresh_token},
};

const SHARED_REFRESH_GRACE: Duration = Duration::seconds(10);
const ENDED_CAPACITY: usize = 64;
const MAX_PLATFORM_CHARS: usize = 32;
const MAX_VERSION_CHARS: usize = 64;
const MAX_REQUIRES: usize = 64;
const MAX_FEATURE_CHARS: usize = 64;

pub(crate) const PASSWORD_METHOD: &str = "pwd";
pub(crate) const OIDC_METHOD: &str = "oidc";

pub(crate) const OTP_METHOD: &str = "otp";
pub(crate) const RECOVERY_METHOD: &str = "recovery";
pub(crate) const HWK_METHOD: &str = "hwk";
pub(crate) const SWK_METHOD: &str = "swk";
pub(crate) const USER_METHOD: &str = "user";
const SECOND_FACTOR_METHODS: [&str; 4] = [OTP_METHOD, RECOVERY_METHOD, HWK_METHOD, SWK_METHOD];

pub(crate) fn signed_in_now(method: &str) -> Authentication {
    signed_in_now_with(&[method])
}

pub(crate) fn signed_in_now_with(methods: &[&str]) -> Authentication {
    let now = OffsetDateTime::now_utc();
    let second_factor = methods
        .iter()
        .any(|method| SECOND_FACTOR_METHODS.contains(method));
    Authentication {
        auth_methods: methods.iter().map(|&method| method.to_owned()).collect(),
        authenticated_at: now,
        second_factor_at: second_factor.then_some(now),
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Sessions {
    db: Db,
    tenant: TenantId,
    keys: Keys,
    access_ttl: Duration,
    refresh_ttl: Duration,
    ended: broadcast::Sender<UserId>,
}

impl Sessions {
    pub(crate) fn new(
        db: Db,
        keys: Keys,
        tenant: TenantId,
        (access_ttl, refresh_ttl): (Duration, Duration),
    ) -> Self {
        Self {
            db,
            tenant,
            keys,
            access_ttl,
            refresh_ttl,
            ended: broadcast::channel(ENDED_CAPACITY).0,
        }
    }

    pub(crate) fn for_tenant(
        &self,
        keys: Keys,
        tenant: TenantId,
        ttls: (Duration, Duration),
    ) -> Self {
        Self {
            ended: self.ended.clone(),
            ..Self::new(self.db.clone(), keys, tenant, ttls)
        }
    }

    pub(crate) fn access_ttl(&self) -> Duration {
        self.access_ttl
    }

    pub(crate) fn refresh_ttl(&self) -> Duration {
        self.refresh_ttl
    }

    pub(crate) async fn start(
        &self,
        user_id: UserId,
        device: Option<&DeviceInfo>,
        authentication: &Authentication,
    ) -> Result<TokenPair, AuthError> {
        self.require_may_sign_in(user_id).await?;
        let device = device.map(new_device).transpose()?;
        if let Some(device) = device {
            self.db.register_device(user_id, device).await?;
        }
        let session_id = Uuid::now_v7();
        let refresh_token = new_refresh_token();
        self.db
            .start_session(
                session_id,
                user_id,
                device.map(|device| device.id),
                authentication,
                &hash_refresh_token(&refresh_token),
                self.refresh_expiry(),
            )
            .await?;
        self.pair(user_id, session_id, refresh_token)
    }

    pub(crate) async fn refresh(
        &self,
        refresh_token: &str,
        shared: bool,
    ) -> Result<TokenPair, AuthError> {
        let stored = self
            .db
            .find_refresh_token(self.tenant, &hash_refresh_token(refresh_token))
            .await?
            .ok_or(AuthError::InvalidCredentials)?;
        let now = OffsetDateTime::now_utc();
        if let Some(revoked_at) = stored.revoked_at {
            if shared && now - revoked_at <= SHARED_REFRESH_GRACE {
                return self.rejoin(stored.user_id, stored.family_id).await;
            }
            self.end(stored.user_id, stored.family_id).await?;
            Err(AuthError::InvalidCredentials)
        } else if stored.expires_at <= now {
            Err(AuthError::InvalidCredentials)
        } else if self.db.revoke_refresh_token(stored.id).await? {
            self.continue_session(stored.user_id, stored.family_id)
                .await
        } else if shared {
            self.rejoin(stored.user_id, stored.family_id).await
        } else {
            self.end(stored.user_id, stored.family_id).await?;
            Err(AuthError::InvalidCredentials)
        }
    }

    async fn rejoin(&self, user_id: UserId, session_id: Uuid) -> Result<TokenPair, AuthError> {
        self.require(session_id, user_id).await?;
        self.pair(user_id, session_id, String::new())
    }

    async fn continue_session(
        &self,
        user_id: UserId,
        session_id: Uuid,
    ) -> Result<TokenPair, AuthError> {
        let refresh_token = new_refresh_token();
        let continued = self
            .db
            .continue_session(
                session_id,
                user_id,
                &hash_refresh_token(&refresh_token),
                self.refresh_expiry(),
            )
            .await?;
        if continued {
            self.pair(user_id, session_id, refresh_token)
        } else {
            Err(AuthError::InvalidCredentials)
        }
    }

    pub(crate) async fn start_for_extension(
        &self,
        user_id: UserId,
        parent: Uuid,
        label: &str,
    ) -> Result<TokenPair, AuthError> {
        if !DEVICE_SESSION_LABELS.contains(&label) {
            return Err(AuthError::InvalidInput("unknown device session label"));
        }
        self.require_may_sign_in(user_id).await?;
        let session_id = Uuid::now_v7();
        let refresh_token = new_refresh_token();
        let started = self
            .db
            .start_device_session(
                parent,
                user_id,
                label,
                session_id,
                &hash_refresh_token(&refresh_token),
                self.refresh_expiry(),
            )
            .await?;
        if started.is_none() {
            return Err(AuthError::InvalidInput(
                "only an app session that names its device can start another",
            ));
        }
        self.ended(user_id);
        self.pair(user_id, session_id, refresh_token)
    }

    pub(crate) async fn logout(&self, refresh_token: &str) -> Result<(), AuthError> {
        if let Some(stored) = self
            .db
            .find_refresh_token(self.tenant, &hash_refresh_token(refresh_token))
            .await?
        {
            self.end(stored.user_id, stored.family_id).await?;
        }
        Ok(())
    }

    async fn end(&self, user_id: UserId, session_id: Uuid) -> Result<(), AuthError> {
        self.db.end_session(session_id).await?;
        self.ended(user_id);
        Ok(())
    }

    pub(crate) fn ended(&self, user_id: UserId) {
        let _ = self.ended.send(user_id);
    }

    pub(crate) fn ended_sessions(&self) -> broadcast::Receiver<UserId> {
        self.ended.subscribe()
    }

    pub(crate) async fn is_live(&self, grant: &Grant) -> Result<bool, AuthError> {
        Ok(self
            .db
            .live_session(self.tenant, grant.session_id, grant.user_id)
            .await?
            .is_some())
    }

    pub(crate) async fn verify_access(&self, token: &str) -> Result<Access, AuthError> {
        let claims = decode_access(&self.keys, token)?;
        let session = self.require(claims.sid, claims.sub).await?;
        Ok(Access {
            claims,
            device_id: session.device_id,
        })
    }

    pub(crate) async fn require(
        &self,
        session_id: Uuid,
        user_id: UserId,
    ) -> Result<LiveSession, AuthError> {
        self.db
            .live_session(self.tenant, session_id, user_id)
            .await?
            .ok_or(AuthError::InvalidCredentials)
    }

    pub(crate) async fn authentication(
        &self,
        session_id: Uuid,
        user_id: UserId,
    ) -> Result<Authentication, AuthError> {
        self.db
            .session_authentication(self.tenant, session_id, user_id)
            .await?
            .ok_or(AuthError::InvalidCredentials)
    }

    pub(crate) async fn confirm(
        &self,
        session_id: Uuid,
        user_id: UserId,
        with: Confirmation,
    ) -> Result<(), AuthError> {
        if self.db.confirm_session(session_id, user_id, with).await? {
            Ok(())
        } else {
            Err(AuthError::InvalidCredentials)
        }
    }

    pub(crate) async fn end_others(&self, user_id: UserId, keep: Uuid) -> Result<(), AuthError> {
        self.db.end_other_sessions(user_id, keep).await?;
        self.ended(user_id);
        Ok(())
    }

    pub(crate) async fn device(
        &self,
        grant: &Grant,
        device: &DeviceInfo,
    ) -> Result<Uuid, AuthError> {
        if let Some(current) = grant.device_id {
            let client = new_device(device)?;
            self.db
                .set_device_client(grant.user_id, current, client.version, client.requires)
                .await?;
            return Ok(current);
        }
        let device = new_device(device)?;
        self.db.register_device(grant.user_id, device).await?;
        self.db
            .attach_device(grant.session_id, grant.user_id, device.id)
            .await?;
        Ok(device.id)
    }

    pub(crate) async fn require_may_sign_in(&self, user_id: UserId) -> Result<(), AuthError> {
        let user = self
            .db
            .find_user(user_id)
            .await?
            .filter(|user| user.tenant_id == self.tenant)
            .ok_or(AuthError::InvalidCredentials)?;
        if user.may_sign_in() {
            Ok(())
        } else {
            Err(AuthError::AccountDisabled)
        }
    }

    fn refresh_expiry(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc() + self.refresh_ttl
    }

    fn pair(
        &self,
        user_id: UserId,
        session_id: Uuid,
        refresh_token: String,
    ) -> Result<TokenPair, AuthError> {
        Ok(TokenPair {
            access_token: encode_access(&self.keys, user_id, session_id, self.access_ttl)?,
            refresh_token,
            expires_in: self.access_ttl.whole_seconds(),
        })
    }
}

fn new_device(device: &DeviceInfo) -> Result<NewDevice<'_>, AuthError> {
    let name = device_name(&device.name).ok_or(AuthError::InvalidInput(
        "device name must be 1-100 characters",
    ))?;
    let platform = device.platform.trim();
    if !(1..=MAX_PLATFORM_CHARS).contains(&platform.chars().count()) {
        return Err(AuthError::InvalidInput(
            "device platform must be 1-32 characters",
        ));
    }
    let version = device
        .version
        .as_deref()
        .map(str::trim)
        .filter(|version| !version.is_empty());
    if version.is_some_and(|version| version.chars().count() > MAX_VERSION_CHARS) {
        return Err(AuthError::InvalidInput(
            "client version must be at most 64 characters",
        ));
    }
    if device.requires.len() > MAX_REQUIRES
        || device
            .requires
            .iter()
            .any(|feature| feature.chars().count() > MAX_FEATURE_CHARS)
    {
        return Err(AuthError::InvalidInput(
            "a client may require at most 64 features of at most 64 characters",
        ));
    }
    Ok(NewDevice {
        id: device.id,
        name,
        platform,
        version,
        requires: &device.requires,
    })
}

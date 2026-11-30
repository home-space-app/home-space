use axum::{
    Json, Router,
    extract::State,
    http::{
        HeaderMap, StatusCode,
        header::{CACHE_CONTROL, REFERRER_POLICY, SET_COOKIE},
    },
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use protocol::{
    ChangePasswordRequest, DeviceSessionRequest, LoginRequest, Me, OidcCallbackQuery,
    OidcExchangeRequest, OidcProvider, OidcStartQuery, Providers, ReauthenticateRequest,
    RefreshRequest, TicketRequest, TicketResponse, TokenPair,
};

use auth::ReauthProof;

use crate::extract::{ApiJson, ApiQuery};
use crate::{
    ApiError, AppState,
    browser::{Browser, WebAuthnSites, refresh_cookie},
    extract::{AuthUser, ClientIp, Tenant},
};

const BROWSER_PROVIDER_NAME: &str = "your browser";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/providers", get(providers))
        .route("/auth/oidc/start", get(oidc_start))
        .route("/auth/oidc/callback", get(oidc_callback))
        .route("/auth/oidc/exchange", post(oidc_exchange))
        .route("/auth/login", post(login))
        .route("/auth/refresh", post(refresh))
        .route("/auth/logout", post(logout))
        .route("/auth/device-sessions", post(device_session))
        .route("/me", get(me))
        .route("/me/password", post(change_password))
        .route("/me/reauthenticate", post(reauthenticate))
        .route("/tickets", post(ticket))
}

async fn providers(
    State(state): State<AppState>,
    tenant: Tenant,
    headers: HeaderMap,
) -> Json<Providers> {
    let mut providers = tenant.auth.providers();
    providers.passkeys = WebAuthnSites::of(&headers, &tenant).rp_id().is_some();
    providers.browser_login = state.serves_web && (providers.password || providers.oidc.is_some());
    if providers.browser_login && providers.oidc.is_none() {
        providers.oidc = Some(OidcProvider {
            name: BROWSER_PROVIDER_NAME.to_owned(),
            browser: true,
        });
    }
    Json(providers)
}

async fn oidc_start(
    State(state): State<AppState>,
    tenant: Tenant,
    ClientIp(address): ClientIp,
    ApiQuery(query): ApiQuery<OidcStartQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let url = if state.serves_web && tenant.auth.providers().oidc.is_none() {
        tenant
            .auth
            .browser_start(
                &query.redirect_uri,
                &query.code_challenge,
                None,
                None,
                address,
            )
            .await?
    } else {
        tenant
            .auth
            .oidc_start(&query.redirect_uri, &query.code_challenge, address)
            .await?
    };
    Ok((
        [
            (CACHE_CONTROL, "no-store"),
            (REFERRER_POLICY, "no-referrer"),
        ],
        Redirect::to(&url),
    ))
}

async fn oidc_callback(
    tenant: Tenant,
    ApiQuery(query): ApiQuery<OidcCallbackQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let code = query.code.as_deref().filter(|code| !code.is_empty());
    let url = tenant
        .auth
        .oidc_callback(
            query.state.as_deref().filter(|state| !state.is_empty()),
            code,
        )
        .await?;
    Ok((
        [
            (CACHE_CONTROL, "no-store"),
            (REFERRER_POLICY, "no-referrer"),
        ],
        Redirect::to(&url),
    ))
}

async fn oidc_exchange(
    State(state): State<AppState>,
    tenant: Tenant,
    ClientIp(address): ClientIp,
    headers: HeaderMap,
    ApiJson(request): ApiJson<OidcExchangeRequest>,
) -> Result<Response, ApiError> {
    let browser = browser(request.cookie, &headers, &tenant)?;
    let (code, verifier, device) = (
        &request.code,
        &request.code_verifier,
        request.device.as_ref(),
    );
    let pair = if state.serves_web && tenant.auth.providers().oidc.is_none() {
        tenant
            .auth
            .browser_exchange(code, verifier, device, address)
            .await?
    } else {
        tenant.auth.oidc_exchange(code, verifier, device).await?
    };
    Ok(session(&tenant, pair, browser))
}

async fn login(
    tenant: Tenant,
    ClientIp(address): ClientIp,
    headers: HeaderMap,
    ApiJson(request): ApiJson<LoginRequest>,
) -> Result<Response, ApiError> {
    let browser = browser(request.cookie, &headers, &tenant)?;
    let pair = tenant
        .auth
        .login_with(
            &request.username,
            &request.password,
            request.device.as_ref(),
            address,
            request.two_step,
        )
        .await?;
    Ok(session(&tenant, pair, browser))
}

async fn refresh(
    tenant: Tenant,
    headers: HeaderMap,
    ApiJson(request): ApiJson<RefreshRequest>,
) -> Result<Response, ApiError> {
    let from_cookie = request.refresh_token.is_none();
    let browser = browser(request.cookie || from_cookie, &headers, &tenant)?;
    let token = request
        .refresh_token
        .as_deref()
        .or_else(|| refresh_cookie(&headers))
        .ok_or(ApiError::Unauthorized)?;
    let refreshed = match browser {
        Some(_) => tenant.auth.refresh_shared(token).await,
        None => tenant.auth.refresh(token).await,
    };
    match (refreshed, browser) {
        (Ok(pair), browser) => Ok(session(&tenant, pair, browser)),
        (Err(err @ auth::AuthError::InvalidCredentials), Some(browser)) => {
            Ok(([(SET_COOKIE, browser.forget())], ApiError::from(err)).into_response())
        }
        (Err(err), _) => Err(err.into()),
    }
}

async fn logout(
    tenant: Tenant,
    headers: HeaderMap,
    ApiJson(request): ApiJson<RefreshRequest>,
) -> Result<Response, ApiError> {
    let from_cookie = request.refresh_token.is_none();
    let browser = browser(request.cookie || from_cookie, &headers, &tenant)?;
    let token = request
        .refresh_token
        .as_deref()
        .or_else(|| refresh_cookie(&headers));
    if let Some(token) = token {
        tenant.auth.logout(token).await?;
    }
    Ok(match browser {
        Some(browser) => (StatusCode::NO_CONTENT, [(SET_COOKIE, browser.forget())]).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    })
}

async fn device_session(
    tenant: Tenant,
    user: AuthUser,
    ApiJson(request): ApiJson<DeviceSessionRequest>,
) -> Result<Json<TokenPair>, ApiError> {
    let pair = tenant
        .auth
        .start_device_session(user.id, user.session_id, &request.label)
        .await?;
    Ok(Json(pair))
}

pub(super) fn browser(
    uses_cookie: bool,
    headers: &HeaderMap,
    tenant: &Tenant,
) -> Result<Option<Browser>, ApiError> {
    uses_cookie
        .then(|| Browser::of(headers, tenant))
        .transpose()
}

pub(super) fn session(tenant: &Tenant, mut pair: TokenPair, browser: Option<Browser>) -> Response {
    let Some(browser) = browser else {
        return Json(pair).into_response();
    };
    let token = std::mem::take(&mut pair.refresh_token);
    if token.is_empty() {
        Json(pair).into_response()
    } else {
        let cookie = browser.keep(&token, tenant.auth.refresh_ttl());
        ([(SET_COOKIE, cookie)], Json(pair)).into_response()
    }
}

async fn me(tenant: Tenant, user: AuthUser) -> Result<Json<Me>, ApiError> {
    Ok(Json(tenant.accounts.me(user.id).await?))
}

async fn change_password(
    tenant: Tenant,
    user: AuthUser,
    ApiJson(request): ApiJson<ChangePasswordRequest>,
) -> Result<StatusCode, ApiError> {
    tenant
        .auth
        .change_password(
            user.id,
            user.session_id,
            &request.current_password,
            &request.new_password,
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reauthenticate(
    tenant: Tenant,
    user: AuthUser,
    ApiJson(request): ApiJson<ReauthenticateRequest>,
) -> Result<StatusCode, ApiError> {
    let proof = match (&request.password, &request.code, &request.webauthn) {
        (Some(password), _, _) => ReauthProof::Password(password),
        (None, Some(code), _) => ReauthProof::Code(code),
        (None, None, Some(answer)) => ReauthProof::WebAuthn {
            challenge_id: answer.challenge_id,
            answer: &answer.credential,
        },
        (None, None, None) => {
            return Err(ApiError::BadRequest("the password is missing".to_owned()));
        }
    };
    tenant
        .auth
        .reauthenticate(user.id, user.session_id, proof)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn ticket(
    State(state): State<AppState>,
    tenant: Tenant,
    user: AuthUser,
    ApiJson(request): ApiJson<TicketRequest>,
) -> Result<Json<TicketResponse>, ApiError> {
    match request {
        TicketRequest::Download { node_id }
        | TicketRequest::DownloadVersion { node_id, .. }
        | TicketRequest::Stream { node_id } => {
            state.files.nodes.get(user.id, node_id).await?;
        }
        TicketRequest::TransferItem { transfer_id, .. }
        | TicketRequest::TransferArchive { transfer_id } => {
            let (transfer, _) = state.files.transfers.transfer(user.id, transfer_id).await?;
            if transfer.recipient_id != user.id {
                return Err(ApiError::Forbidden);
            }
        }
        TicketRequest::SharedFile { share_id, .. }
        | TicketRequest::SharedArchive { share_id }
        | TicketRequest::SharedStream { share_id, .. } => {
            tenant.shares.received(user.id, share_id).await?;
        }
        TicketRequest::Events => {}
    }
    Ok(Json(tenant.auth.issue_ticket(
        user.id,
        user.session_id,
        &request,
    )?))
}

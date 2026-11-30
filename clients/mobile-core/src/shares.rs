use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use client_core::share::{
    Audience, Expiry, ShareDraft, matching_share, share_subtitle, share_title, stop_sharing_note,
    stop_sharing_question, you,
};
use protocol::{Node, NodeKind, Share, UpdateShare, UserId, UserRef};
use time::{Duration, OffsetDateTime};

use crate::{CoreClient, CoreError, Entry, EntryKind, off_ui_thread, parse_id};

const PICKED_DATE_AHEAD: Duration = Duration::days(7);
const INVALID_CODE: &str = "invalid";

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ShareExpiry {
    Day,
    Week,
    Month,
    Never,
    Date,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ShareAudience {
    People,
    Link,
}

impl From<Audience> for ShareAudience {
    fn from(audience: Audience) -> Self {
        match audience {
            Audience::People => Self::People,
            Audience::Link => Self::Link,
        }
    }
}

impl From<ShareAudience> for Audience {
    fn from(audience: ShareAudience) -> Self {
        match audience {
            ShareAudience::People => Self::People,
            ShareAudience::Link => Self::Link,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SharePerson {
    pub id: String,
    pub username: String,
    pub added_at: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ShareSaved {
    Created,
    Updated,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ShareFormState {
    pub title: String,
    pub subtitle: String,
    pub audience: ShareAudience,
    pub owner: String,
    pub people: Vec<SharePerson>,
    pub has_share: bool,
    pub stop_question: String,
    pub stop_note: String,
    pub url: Option<String>,
    pub require_password: bool,
    pub editing_password: bool,
    pub offers_change_password: bool,
    pub expiry: ShareExpiry,
    pub expires_at: Option<SystemTime>,
}

struct Tab {
    share: Option<Share>,
    draft: ShareDraft,
}

impl Tab {
    fn new(audience: Audience) -> Self {
        Self {
            share: None,
            draft: ShareDraft::for_audience(audience),
        }
    }

    fn show(&mut self, share: Share) {
        self.draft = ShareDraft::of(&share);
        self.share = Some(share);
    }
}

struct Inner {
    audience: Audience,
    people: Tab,
    link: Tab,
    users: Vec<UserRef>,
}

impl Inner {
    fn tab(&self) -> &Tab {
        match self.audience {
            Audience::People => &self.people,
            Audience::Link => &self.link,
        }
    }

    fn tab_mut(&mut self) -> &mut Tab {
        match self.audience {
            Audience::People => &mut self.people,
            Audience::Link => &mut self.link,
        }
    }
}

#[derive(uniffi::Object)]
pub struct ShareForm {
    client: api_client::Client,
    nodes: Vec<Node>,
    owner: String,
    inner: Mutex<Inner>,
}

impl ShareForm {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn person(user: &UserRef, added_at: Option<SystemTime>) -> SharePerson {
    SharePerson {
        id: user.id.to_string(),
        username: user.username.clone(),
        added_at,
    }
}

#[uniffi::export]
impl ShareForm {
    pub fn state(&self) -> ShareFormState {
        let inner = self.lock();
        let link = &inner.link.draft;
        let draft = &inner.tab().draft;
        let saved = inner.people.share.as_ref();
        let people = inner
            .people
            .draft
            .recipients()
            .iter()
            .map(|user| {
                let added_at = saved.and_then(|share| {
                    share
                        .recipients
                        .iter()
                        .find(|recipient| recipient.user.id == user.id)
                        .map(|recipient| SystemTime::from(recipient.added_at))
                });
                person(user, added_at)
            })
            .collect();
        ShareFormState {
            title: share_title(&self.nodes),
            subtitle: share_subtitle(&self.nodes),
            audience: inner.audience.into(),
            owner: you(&self.owner),
            people,
            has_share: inner.tab().share.is_some(),
            stop_question: stop_sharing_question(&self.nodes),
            stop_note: stop_sharing_note(inner.audience).to_owned(),
            url: inner
                .link
                .share
                .as_ref()
                .and_then(|share| share.token.as_deref())
                .map(|token| self.client.share_url(token)),
            require_password: link.require_password,
            editing_password: link.editing_password(),
            offers_change_password: link.offers_change_password(),
            expiry: chip(draft.expiry),
            expires_at: draft
                .expires_at(OffsetDateTime::now_utc())
                .map(SystemTime::from),
        }
    }

    pub fn set_audience(&self, audience: ShareAudience) {
        self.lock().audience = audience.into();
    }

    pub fn candidates(&self, query: String) -> Vec<SharePerson> {
        let inner = self.lock();
        inner
            .people
            .draft
            .candidates(&inner.users, &query)
            .into_iter()
            .map(|user| person(user, None))
            .collect()
    }

    pub fn add_person(&self, id: String) {
        let mut inner = self.lock();
        if let Some(user) = inner
            .users
            .iter()
            .find(|user| user.id.to_string() == id)
            .cloned()
        {
            inner.people.draft.add_recipient(user);
        }
    }

    pub fn remove_person(&self, id: String) -> Result<(), CoreError> {
        let id: UserId = id.parse().map_err(|_| CoreError::InvalidId { id })?;
        self.lock().people.draft.remove_recipient(id);
        Ok(())
    }

    pub fn set_require_password(&self, require: bool) {
        self.lock().link.draft.set_require_password(require);
    }

    pub fn set_password(&self, password: String) {
        self.lock().link.draft.password = password;
    }

    pub fn change_password(&self) {
        self.lock().link.draft.change_password();
    }

    pub fn set_expiry(&self, expiry: ShareExpiry) {
        let mut inner = self.lock();
        let now = OffsetDateTime::now_utc();
        let draft = &mut inner.tab_mut().draft;
        draft.expiry = match expiry {
            ShareExpiry::Day => Expiry::Day,
            ShareExpiry::Week => Expiry::Week,
            ShareExpiry::Month => Expiry::Month,
            ShareExpiry::Never => Expiry::Never,
            ShareExpiry::Date => match draft.expiry {
                picked @ Expiry::On(_) => picked,
                _ => Expiry::On(draft.expires_at(now).unwrap_or(now + PICKED_DATE_AHEAD)),
            },
        };
    }

    pub fn pick_date(&self, at: SystemTime) {
        self.lock().tab_mut().draft.expiry = Expiry::On(OffsetDateTime::from(at));
    }

    pub async fn save(&self) -> Result<ShareSaved, CoreError> {
        let now = OffsetDateTime::now_utc();
        let (saved, draft) = {
            let inner = self.lock();
            let tab = inner.tab();
            (tab.share.as_ref().map(|share| share.id), tab.draft.clone())
        };
        let client = self.client.clone();
        match saved {
            Some(id) => {
                let request = draft.update_request(now).map_err(invalid)?;
                if request == UpdateShare::default() {
                    return Ok(ShareSaved::Updated);
                }
                let share =
                    off_ui_thread(async move { client.update_share(id, &request).await }).await?;
                self.lock().tab_mut().show(share);
                Ok(ShareSaved::Updated)
            }
            None => {
                let ids = self.nodes.iter().map(|node| node.id).collect();
                let request = draft.create_request(ids, now).map_err(invalid)?;
                let share =
                    off_ui_thread(async move { client.create_share(&request).await }).await?;
                let made_link = share.is_link();
                self.lock().tab_mut().show(share);
                Ok(if made_link {
                    ShareSaved::Created
                } else {
                    ShareSaved::Updated
                })
            }
        }
    }

    pub async fn stop(&self) -> Result<(), CoreError> {
        let Some(id) = self.lock().tab().share.as_ref().map(|share| share.id) else {
            return Ok(());
        };
        let client = self.client.clone();
        off_ui_thread(async move { client.delete_share(id).await }).await?;
        let mut inner = self.lock();
        let audience = inner.audience;
        *inner.tab_mut() = Tab::new(audience);
        Ok(())
    }
}

#[uniffi::export]
impl CoreClient {
    pub async fn share_form(
        &self,
        entries: Vec<Entry>,
        owner: String,
    ) -> Result<Arc<ShareForm>, CoreError> {
        let nodes = entries.iter().map(node_of).collect::<Result<Vec<_>, _>>()?;
        let client = self.inner.clone();
        let first = nodes.first().map(|node| node.id);
        let (shares, users) =
            off_ui_thread(async move { tokio::try_join!(client.shares(first), client.users()) })
                .await?;
        let ids: Vec<_> = nodes.iter().map(|node| node.id).collect();
        let mut inner = Inner {
            audience: Audience::People,
            people: Tab::new(Audience::People),
            link: Tab::new(Audience::Link),
            users,
        };
        let with_people = matching_share(&shares, &ids, Audience::People).cloned();
        let with_link = matching_share(&shares, &ids, Audience::Link).cloned();
        if with_people.is_none() && with_link.is_some() {
            inner.audience = Audience::Link;
        }
        if let Some(found) = with_people {
            inner.people.show(found);
        }
        if let Some(found) = with_link {
            inner.link.show(found);
        }
        Ok(Arc::new(ShareForm {
            client: self.inner.clone(),
            nodes,
            owner,
            inner: Mutex::new(inner),
        }))
    }
}

fn chip(expiry: Expiry) -> ShareExpiry {
    match expiry {
        Expiry::Day => ShareExpiry::Day,
        Expiry::Week => ShareExpiry::Week,
        Expiry::Month => ShareExpiry::Month,
        Expiry::Never => ShareExpiry::Never,
        Expiry::On(_) => ShareExpiry::Date,
    }
}

fn invalid(problem: client_core::share::DraftError) -> CoreError {
    CoreError::Failed {
        code: INVALID_CODE.to_owned(),
        detail: problem.message().to_owned(),
    }
}

fn node_of(entry: &Entry) -> Result<Node, CoreError> {
    let updated_at = OffsetDateTime::from(entry.updated_at);
    Ok(Node {
        id: parse_id(&entry.id)?,
        parent_id: entry.parent_id.as_deref().map(parse_id).transpose()?,
        kind: match entry.kind {
            EntryKind::Folder => NodeKind::Folder,
            EntryKind::File => NodeKind::File,
        },
        name: entry.name.clone(),
        size: entry.size,
        sha256: entry.sha256.clone(),
        mime: entry.mime.clone(),
        version: entry.version,
        created_at: updated_at,
        updated_at,
        edited_on: None,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::tests::node;

    const SHARE_ID: &str = "00000000-0000-0000-0000-0000000000a1";
    const TOKEN: &str = "0123456789abcdef0123456789abcdef";
    const DANA: &str = "00000000-0000-0000-0000-0000000000d1";

    async fn signed_in(server: &MockServer) -> CoreClient {
        Mock::given(method("POST"))
            .and(path("/api/v1/auth/login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({ "access_token": "a", "refresh_token": "r", "expires_in": 900 }),
            ))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v1/me"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "00000000-0000-0000-0000-000000000001",
                "username": "alice",
                "lost_and_found_id": "00000000-0000-0000-0000-0000000000f0",
            })))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v1/users"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "id": DANA, "username": "dana" },
                { "id": "00000000-0000-0000-0000-0000000000d2", "username": "daniel" },
            ])))
            .mount(server)
            .await;
        let client = CoreClient::new(server.uri());
        client
            .login("alice".to_owned(), "pw".to_owned())
            .await
            .expect("login");
        client
    }

    fn entry(name: &str) -> Entry {
        serde_json::from_value::<Node>(node(name, "file", 3))
            .expect("node")
            .into()
    }

    async fn shares_answer(server: &MockServer, shares: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path("/api/v1/shares"))
            .respond_with(ResponseTemplate::new(200).set_body_json(shares))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn a_new_link_is_made_and_shown() {
        let server = MockServer::start().await;
        let client = signed_in(&server).await;
        shares_answer(&server, json!([])).await;
        let file = entry("a.txt");
        Mock::given(method("POST"))
            .and(path("/api/v1/shares"))
            .and(body_partial_json(json!({ "node_ids": [file.id] })))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": SHARE_ID,
                "token": TOKEN,
                "items": [node("a.txt", "file", 3)],
                "has_password": false,
                "permission": "read",
                "expires_at": null,
                "created_at": "2026-11-15T10:00:00Z",
            })))
            .expect(1)
            .mount(&server)
            .await;

        let form = client
            .share_form(vec![file], "alice".to_owned())
            .await
            .expect("form");
        form.set_audience(ShareAudience::Link);
        assert_eq!(form.state().url, None);
        assert_eq!(form.state().expiry, ShareExpiry::Week);
        assert_eq!(form.save().await.expect("save"), ShareSaved::Created);

        assert_eq!(
            form.state().url,
            Some(format!("{}/s/{TOKEN}", server.uri()))
        );
    }

    #[tokio::test]
    async fn a_short_password_is_refused_before_asking_the_server() {
        let server = MockServer::start().await;
        let client = signed_in(&server).await;
        shares_answer(&server, json!([])).await;
        let form = client
            .share_form(vec![entry("a.txt")], "alice".to_owned())
            .await
            .expect("form");
        form.set_audience(ShareAudience::Link);
        form.set_require_password(true);
        form.set_password("short".to_owned());

        let err = form.save().await.expect_err("refused");

        assert!(matches!(err, CoreError::Failed { code, .. } if code == INVALID_CODE));
    }

    #[tokio::test]
    async fn the_link_of_the_entries_is_edited() {
        let server = MockServer::start().await;
        let client = signed_in(&server).await;
        let file = entry("a.txt");
        Mock::given(method("GET"))
            .and(path("/api/v1/shares"))
            .and(query_param("node_id", file.id.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": SHARE_ID,
                "token": TOKEN,
                "items": [node("a.txt", "file", 3)],
                "has_password": true,
                "permission": "read",
                "expires_at": null,
                "created_at": "2026-11-15T10:00:00Z",
            }])))
            .mount(&server)
            .await;

        let state = client
            .share_form(vec![file], "alice".to_owned())
            .await
            .expect("form")
            .state();

        assert_eq!(state.audience, ShareAudience::Link);
        assert!(state.url.is_some());
        assert!(state.offers_change_password);
        assert_eq!(state.expiry, ShareExpiry::Never);
    }

    #[tokio::test]
    async fn a_share_with_people_is_made_and_closes() {
        let server = MockServer::start().await;
        let client = signed_in(&server).await;
        shares_answer(&server, json!([])).await;
        let file = entry("a.txt");
        Mock::given(method("POST"))
            .and(path("/api/v1/shares"))
            .and(body_partial_json(
                json!({ "node_ids": [file.id], "recipients": [DANA] }),
            ))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": SHARE_ID,
                "items": [node("a.txt", "file", 3)],
                "has_password": false,
                "permission": "read",
                "expires_at": null,
                "created_at": "2026-11-15T10:00:00Z",
                "recipients": [{
                    "user": { "id": DANA, "username": "dana" },
                    "permission": "read",
                    "added_at": "2026-11-15T10:00:00Z"
                }]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let form = client
            .share_form(vec![file], "alice".to_owned())
            .await
            .expect("form");
        let state = form.state();
        assert_eq!(state.audience, ShareAudience::People);
        assert_eq!(state.owner, "alice (you)");
        assert_eq!(state.expiry, ShareExpiry::Never);
        let found = form.candidates("DAN".to_owned());
        assert_eq!(found.len(), 2);
        form.add_person(DANA.to_owned());
        assert_eq!(form.candidates("dan".to_owned()).len(), 1);

        assert_eq!(form.save().await.expect("save"), ShareSaved::Updated);
        let people = form.state().people;
        assert_eq!(people.len(), 1);
        assert!(people[0].added_at.is_some());
    }

    #[tokio::test]
    async fn a_share_with_no_one_is_refused() {
        let server = MockServer::start().await;
        let client = signed_in(&server).await;
        shares_answer(&server, json!([])).await;
        let form = client
            .share_form(vec![entry("a.txt")], "alice".to_owned())
            .await
            .expect("form");
        form.add_person(DANA.to_owned());
        form.remove_person(DANA.to_owned()).expect("remove");

        let err = form.save().await.expect_err("refused");

        assert!(matches!(err, CoreError::Failed { code, .. } if code == INVALID_CODE));
    }
}

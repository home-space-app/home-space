use super::*;
use crate::{GroupId, SharePermission};
use crate::{NewNode, SharedAccess};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789a";

async fn user(db: &Db, name: &str) -> UserId {
    db.create_user(TenantId::DEFAULT, name, "hash")
        .await
        .expect("user")
        .id
}

async fn node(db: &Db, owner: UserId, parent: Option<NodeId>, kind: NodeKind) -> Node {
    db.create_node(
        owner,
        NewNode {
            id: NodeId::new(),
            parent_id: parent,
            kind,
            name: Uuid::now_v7().to_string(),
            size: 0,
            sha256: None,
            mime: String::new(),
        },
    )
    .await
    .expect("node")
}

fn new_share(token: &str) -> NewShareLink<'_> {
    NewShareLink {
        id: Uuid::now_v7(),
        token,
        password_hash: None,
        permission: SharePermission::Read,
        expires_at: None,
    }
}

#[db::test]
async fn a_node_inside_a_shared_folder_is_reachable(db: Db) {
    let alice = user(&db, "alice").await;
    let folder = node(&db, alice, None, NodeKind::Folder).await;
    let inner = node(&db, alice, Some(folder.id), NodeKind::Folder).await;
    let file = node(&db, alice, Some(inner.id), NodeKind::File).await;
    let share = db
        .create_share_link(alice, new_share(TOKEN), &[folder.id])
        .await
        .expect("share");
    assert_eq!(
        db.shared_node(share.root(), file.id)
            .await
            .expect("reachable")
            .id,
        file.id
    );
}

#[db::test]
async fn a_sibling_of_a_shared_folder_is_not_reachable(db: Db) {
    let alice = user(&db, "alice").await;
    let parent = node(&db, alice, None, NodeKind::Folder).await;
    let shared = node(&db, alice, Some(parent.id), NodeKind::Folder).await;
    let sibling = node(&db, alice, Some(parent.id), NodeKind::File).await;
    let share = db
        .create_share_link(alice, new_share(TOKEN), &[shared.id])
        .await
        .expect("share");
    assert!(matches!(
        db.shared_node(share.root(), sibling.id).await,
        Err(DbError::NotFound)
    ));
    assert!(matches!(
        db.shared_node(share.root(), parent.id).await,
        Err(DbError::NotFound)
    ));
}

#[db::test]
async fn another_users_node_cannot_be_shared(db: Db) {
    let alice = user(&db, "alice").await;
    let bob = user(&db, "bob").await;
    let theirs = node(&db, bob, None, NodeKind::File).await;
    assert!(matches!(
        db.create_share_link(alice, new_share(TOKEN), &[theirs.id])
            .await,
        Err(DbError::NotFound)
    ));
}

#[db::test]
async fn changing_the_password_raises_its_version(db: Db) {
    let alice = user(&db, "alice").await;
    let file = node(&db, alice, None, NodeKind::File).await;
    let share = db
        .create_share_link(alice, new_share(TOKEN), &[file.id])
        .await
        .expect("share");
    db.update_share(
        alice,
        share.id,
        ShareUpdate {
            password_hash: crate::Patch::Set("phc"),
            ..ShareUpdate::default()
        },
    )
    .await
    .expect("update");
    let updated = db
        .share_by_token(TenantId::DEFAULT, TOKEN)
        .await
        .expect("by token");
    assert_eq!(updated.password_hash.as_deref(), Some("phc"));
    assert_eq!(updated.password_version, share.password_version + 1);
}

#[db::test]
async fn a_new_link_only_reads(db: Db) {
    let alice = user(&db, "alice").await;
    let file = node(&db, alice, None, NodeKind::File).await;
    let share = db
        .create_share_link(alice, new_share(TOKEN), &[file.id])
        .await
        .expect("share");
    assert_eq!(share.permission, SharePermission::Read);
    assert_eq!(
        db.share_by_token(TenantId::DEFAULT, TOKEN)
            .await
            .expect("by token")
            .id,
        share.id
    );
}

#[db::test]
async fn changing_the_expiry_keeps_the_password(db: Db) {
    let alice = user(&db, "alice").await;
    let file = node(&db, alice, None, NodeKind::File).await;
    let new = NewShareLink {
        password_hash: Some("phc"),
        ..new_share(TOKEN)
    };
    let share = db
        .create_share_link(alice, new, &[file.id])
        .await
        .expect("share");
    let expires_at = OffsetDateTime::now_utc() + time::Duration::days(1);
    db.update_share(
        alice,
        share.id,
        ShareUpdate {
            expires_at: crate::Patch::Set(expires_at),
            ..ShareUpdate::default()
        },
    )
    .await
    .expect("update");
    let updated = db
        .share_by_token(TenantId::DEFAULT, TOKEN)
        .await
        .expect("by token");
    assert_eq!(updated.password_hash.as_deref(), Some("phc"));
    assert_eq!(updated.password_version, share.password_version);
    assert!(updated.expires_at.is_some());
}

#[db::test]
async fn deleting_a_share_removes_its_link(db: Db) {
    let alice = user(&db, "alice").await;
    let file = node(&db, alice, None, NodeKind::File).await;
    let share = db
        .create_share_link(alice, new_share(TOKEN), &[file.id])
        .await
        .expect("share");
    db.delete_share(alice, share.id).await.expect("delete");
    assert!(matches!(
        db.share_by_token(TenantId::DEFAULT, TOKEN).await,
        Err(DbError::NotFound)
    ));
}

fn new_user_share<'a>(recipients: &'a [UserId], groups: &'a [GroupId]) -> NewUserShare<'a> {
    NewUserShare {
        id: Uuid::now_v7(),
        expires_at: None,
        recipients,
        groups,
    }
}

#[db::test]
async fn a_share_with_users_only_reads_and_has_no_link(db: Db) {
    let alice = user(&db, "alice").await;
    let bob = user(&db, "bob").await;
    let file = node(&db, alice, None, NodeKind::File).await;
    let share = db
        .create_user_share(alice, new_user_share(&[bob], &[]), &[file.id])
        .await
        .expect("share");
    assert_eq!(share.token, None);
    let recipients = db.share_recipients(&[share.id]).await.expect("recipients");
    let only = &recipients[&share.id];
    assert_eq!(only.len(), 1);
    assert_eq!(only[0].user_id, bob);
    assert_eq!(only[0].username, "bob");
    assert_eq!(only[0].permission, SharePermission::Read);
}

#[db::test]
async fn a_share_cannot_be_for_its_owner(db: Db) {
    let alice = user(&db, "alice").await;
    let file = node(&db, alice, None, NodeKind::File).await;
    assert!(matches!(
        db.create_user_share(alice, new_user_share(&[alice], &[]), &[file.id])
            .await,
        Err(DbError::NotFound)
    ));
}

#[db::test]
async fn a_share_cannot_be_for_an_unknown_user(db: Db) {
    let alice = user(&db, "alice").await;
    let file = node(&db, alice, None, NodeKind::File).await;
    assert!(matches!(
        db.create_user_share(alice, new_user_share(&[UserId::new()], &[]), &[file.id])
            .await,
        Err(DbError::NotFound)
    ));
    assert!(db.owned_shares(alice, None).await.expect("list").is_empty());
}

#[db::test]
async fn shares_stay_within_their_tenant(db: Db) {
    let other = crate::tenants::add_test_tenant(&db).await;
    let alice = user(&db, "alice").await;
    let bob = user(&db, "bob").await;
    let mallory = db
        .create_user(other, "mallory", "hash")
        .await
        .expect("mallory")
        .id;
    let file = node(&db, alice, None, NodeKind::File).await;

    assert!(matches!(
        db.create_user_share(alice, new_user_share(&[bob, mallory], &[]), &[file.id])
            .await,
        Err(DbError::NotFound)
    ));
    let share = db
        .create_user_share(alice, new_user_share(&[bob], &[]), &[file.id])
        .await
        .expect("share");
    assert!(matches!(
        db.update_share(
            alice,
            share.id,
            ShareUpdate {
                recipients: Some(&[mallory]),
                ..ShareUpdate::default()
            },
        )
        .await,
        Err(DbError::NotFound)
    ));
    let recipients = db.share_recipients(&[share.id]).await.expect("recipients");
    assert_eq!(recipients[&share.id].len(), 1);
    assert_eq!(recipients[&share.id][0].user_id, bob);

    let link = db
        .create_share_link(alice, new_share(TOKEN), &[file.id])
        .await
        .expect("link");
    assert_eq!(
        db.share_by_token(TenantId::DEFAULT, TOKEN)
            .await
            .expect("by token")
            .id,
        link.id
    );
    assert!(matches!(
        db.share_by_token(other, TOKEN).await,
        Err(DbError::NotFound)
    ));
}

#[db::test]
async fn changing_recipients_keeps_when_the_others_were_added(db: Db) {
    let alice = user(&db, "alice").await;
    let bob = user(&db, "bob").await;
    let carol = user(&db, "carol").await;
    let dave = user(&db, "dave").await;
    let file = node(&db, alice, None, NodeKind::File).await;
    let share = db
        .create_user_share(alice, new_user_share(&[bob, carol], &[]), &[file.id])
        .await
        .expect("share");
    let before = db.share_recipients(&[share.id]).await.expect("before");
    db.update_share(
        alice,
        share.id,
        ShareUpdate {
            recipients: Some(&[carol, dave]),
            ..ShareUpdate::default()
        },
    )
    .await
    .expect("update");
    let after = db.share_recipients(&[share.id]).await.expect("after");
    let names: Vec<&str> = after[&share.id]
        .iter()
        .map(|recipient| recipient.username.as_str())
        .collect();
    assert_eq!(names, ["carol", "dave"]);
    assert_eq!(
        after[&share.id][0].created_at,
        before[&share.id][1].created_at
    );
}

#[db::test]
async fn the_owner_lists_links_and_shares_with_users(db: Db) {
    let alice = user(&db, "alice").await;
    let bob = user(&db, "bob").await;
    let file = node(&db, alice, None, NodeKind::File).await;
    db.create_share_link(alice, new_share(TOKEN), &[file.id])
        .await
        .expect("link");
    db.create_user_share(alice, new_user_share(&[bob], &[]), &[file.id])
        .await
        .expect("users");
    let shares = db.owned_shares(alice, Some(file.id)).await.expect("list");
    assert_eq!(shares.len(), 2);
    assert_eq!(
        shares.iter().filter(|share| share.token.is_some()).count(),
        1
    );
}

async fn family_with(db: &Db, member: UserId) -> GroupId {
    let group = db
        .create_group(TenantId::DEFAULT, "Family")
        .await
        .expect("group")
        .id;
    db.add_group_member(TenantId::DEFAULT, group, member)
        .await
        .expect("member");
    group
}

async fn received_ids(db: &Db, user: UserId) -> Vec<Uuid> {
    db.received_shares(user, OffsetDateTime::now_utc())
        .await
        .expect("received")
        .into_iter()
        .map(|share| share.id)
        .collect()
}

#[db::test]
async fn a_share_reaches_whoever_is_in_its_group_at_the_time(db: Db) {
    let alice = user(&db, "alice").await;
    let bob = user(&db, "bob").await;
    let carol = user(&db, "carol").await;
    let family = family_with(&db, bob).await;
    let file = node(&db, alice, None, NodeKind::File).await;
    let share = db
        .create_user_share(alice, new_user_share(&[], &[family]), &[file.id])
        .await
        .expect("share");
    assert_eq!(received_ids(&db, bob).await, [share.id]);
    assert!(received_ids(&db, carol).await.is_empty());

    db.add_group_member(TenantId::DEFAULT, family, carol)
        .await
        .expect("join");
    db.remove_group_member(TenantId::DEFAULT, family, bob)
        .await
        .expect("leave");
    assert_eq!(received_ids(&db, carol).await, [share.id]);
    assert!(received_ids(&db, bob).await.is_empty());
    assert!(matches!(
        db.received_share(bob, share.id).await,
        Err(DbError::NotFound)
    ));

    db.delete_group(TenantId::DEFAULT, family)
        .await
        .expect("delete group");
    assert!(received_ids(&db, carol).await.is_empty());
    assert!(
        db.share_groups(&[share.id])
            .await
            .expect("groups")
            .is_empty()
    );
    assert!(db.owned_share(alice, share.id).await.is_ok());
}

#[db::test]
async fn a_share_reached_by_name_and_by_groups_is_received_once(db: Db) {
    let alice = user(&db, "alice").await;
    let bob = user(&db, "bob").await;
    let family = family_with(&db, bob).await;
    let friends = db
        .create_group(TenantId::DEFAULT, "Friends")
        .await
        .expect("group")
        .id;
    for member in [alice, bob] {
        db.add_group_member(TenantId::DEFAULT, friends, member)
            .await
            .expect("member");
    }
    let file = node(&db, alice, None, NodeKind::File).await;
    let share = db
        .create_user_share(
            alice,
            new_user_share(&[bob], &[friends, family, family]),
            &[file.id],
        )
        .await
        .expect("share");

    assert_eq!(received_ids(&db, bob).await, [share.id]);
    assert_eq!(
        db.received_share(bob, share.id).await.expect("received").id,
        share.id
    );
    assert!(received_ids(&db, alice).await.is_empty());
    let groups = db.share_groups(&[share.id]).await.expect("groups");
    let names: Vec<&str> = groups[&share.id]
        .iter()
        .map(|group| group.name.as_str())
        .collect();
    assert_eq!(names, ["Family", "Friends"]);
}

#[db::test]
async fn a_share_is_not_for_another_tenants_group(db: Db) {
    let other = crate::tenants::add_test_tenant(&db).await;
    let foreign = db.create_group(other, "Family").await.expect("group").id;
    let alice = user(&db, "alice").await;
    let bob = user(&db, "bob").await;
    let file = node(&db, alice, None, NodeKind::File).await;

    assert!(matches!(
        db.create_user_share(alice, new_user_share(&[], &[foreign]), &[file.id])
            .await,
        Err(DbError::NotFound)
    ));
    let share = db
        .create_user_share(alice, new_user_share(&[bob], &[]), &[file.id])
        .await
        .expect("share");
    assert!(matches!(
        db.update_share(
            alice,
            share.id,
            ShareUpdate {
                groups: Some(&[foreign]),
                ..ShareUpdate::default()
            },
        )
        .await,
        Err(DbError::NotFound)
    ));
}

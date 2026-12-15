use super::*;

const LAPTOP: &str = "Laptop";

fn device(id: Uuid) -> NewDevice<'static> {
    NewDevice {
        id,
        name: LAPTOP,
        platform: "desktop-linux",
        version: None,
        requires: &[],
    }
}

async fn session(db: &Db, user: UserId, device: Option<Uuid>) -> Uuid {
    let id = Uuid::now_v7();
    let expires = OffsetDateTime::now_utc() + time::Duration::days(1);
    db.start_session(
        id,
        user,
        device,
        &crate::sessions::signed_in_now(),
        id.as_bytes(),
        expires,
    )
    .await
    .expect("session");
    id
}

#[db::test]
async fn signing_in_again_keeps_the_name_the_user_chose(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");
    db.rename_device(alice, id, "Work").await.expect("rename");

    db.register_device(alice, device(id)).await.expect("again");

    let devices = db.devices(alice).await.expect("devices");
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].name, "Work");
}

#[db::test]
async fn users_of_one_install_each_get_their_own_device(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let bob = db
        .create_user(crate::TenantId::DEFAULT, "bob", "x")
        .await
        .expect("bob")
        .id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id)).await.expect("alice");
    db.register_device(bob, device(id)).await.expect("bob");

    assert!(matches!(
        db.rename_device(bob, Uuid::now_v7(), "x").await,
        Err(DbError::NotFound)
    ));
    db.rename_device(bob, id, "Bob's").await.expect("rename");
    assert_eq!(db.devices(alice).await.expect("alice")[0].name, LAPTOP);
}

#[db::test]
async fn signing_out_a_device_ends_only_its_sessions(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let (laptop, phone) = (Uuid::now_v7(), Uuid::now_v7());
    db.register_device(alice, device(laptop))
        .await
        .expect("laptop");
    db.register_device(alice, device(phone))
        .await
        .expect("phone");
    let on_laptop = session(&db, alice, Some(laptop)).await;
    let on_phone = session(&db, alice, Some(phone)).await;
    let unnamed = session(&db, alice, None).await;

    db.sign_out_device(alice, laptop).await.expect("sign out");

    assert_eq!(
        db.live_session(crate::TenantId::DEFAULT, on_laptop, alice)
            .await
            .expect("laptop"),
        None
    );
    assert!(
        db.live_session(crate::TenantId::DEFAULT, on_phone, alice)
            .await
            .expect("phone")
            .is_some()
    );
    assert!(
        db.live_session(crate::TenantId::DEFAULT, unnamed, alice)
            .await
            .expect("unnamed")
            .is_some()
    );
    let signed_in = db
        .devices(alice)
        .await
        .expect("devices")
        .into_iter()
        .map(|device| (device.id, device.signed_in))
        .collect::<Vec<_>>();
    assert_eq!(signed_in.len(), 2);
    assert!(signed_in.contains(&(laptop, false)));
    assert!(signed_in.contains(&(phone, true)));
}

async fn last_seen(db: &Db, user: UserId, id: Uuid, days_ago: i64) {
    let seen_at = DbTime(OffsetDateTime::now_utc() - time::Duration::days(days_ago));
    on_backend!(db.backend.writer(), |pool| sqlx::query(
        "UPDATE devices SET last_seen_at = $3 WHERE user_id = $1 AND id = $2"
    )
    .bind(user)
    .bind(id)
    .bind(seen_at)
    .execute(pool)
    .await
    .map(drop))
    .expect("last seen");
}

fn days_ago(days: i64) -> OffsetDateTime {
    OffsetDateTime::now_utc() - time::Duration::days(days)
}

#[db::test]
async fn a_device_signed_out_for_long_is_forgotten(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");
    last_seen(&db, alice, id, 31).await;

    assert_eq!(db.prune_devices(days_ago(30)).await.expect("prune"), 1);
    assert!(db.devices(alice).await.expect("devices").is_empty());
}

#[db::test]
async fn a_device_signed_out_recently_is_kept(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");
    last_seen(&db, alice, id, 2).await;

    assert_eq!(db.prune_devices(days_ago(30)).await.expect("prune"), 0);
    assert_eq!(db.devices(alice).await.expect("devices").len(), 1);
}

#[db::test]
async fn a_signed_in_device_is_kept(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");
    session(&db, alice, Some(id)).await;
    last_seen(&db, alice, id, 31).await;

    assert_eq!(db.prune_devices(days_ago(30)).await.expect("prune"), 0);
}

#[db::test]
async fn touching_a_device_marks_it_seen(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");
    last_seen(&db, alice, id, 2).await;

    db.touch_device(alice, id).await.expect("touch");

    let seen = db.devices(alice).await.expect("devices")[0].last_seen_at;
    assert!(seen > days_ago(1));
}

#[db::test]
async fn a_session_without_a_device_takes_the_one_attached(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");
    let unnamed = session(&db, alice, None).await;

    db.attach_device(unnamed, alice, id).await.expect("attach");

    let live = db
        .live_session(crate::TenantId::DEFAULT, unnamed, alice)
        .await
        .expect("live");
    assert_eq!(live.map(|live| live.device_id), Some(Some(id)));
}

#[db::test]
async fn a_session_keeps_the_device_it_has(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let (laptop, other) = (Uuid::now_v7(), Uuid::now_v7());
    db.register_device(alice, device(laptop))
        .await
        .expect("laptop");
    db.register_device(alice, device(other))
        .await
        .expect("other");
    let on_laptop = session(&db, alice, Some(laptop)).await;

    db.attach_device(on_laptop, alice, other)
        .await
        .expect("attach");

    let live = db
        .live_session(crate::TenantId::DEFAULT, on_laptop, alice)
        .await
        .expect("live");
    assert_eq!(live.map(|live| live.device_id), Some(Some(laptop)));
}

#[db::test]
async fn another_users_device_cannot_be_signed_out(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let bob = db
        .create_user(crate::TenantId::DEFAULT, "bob", "x")
        .await
        .expect("bob")
        .id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");
    let on_laptop = session(&db, alice, Some(id)).await;

    assert!(matches!(
        db.sign_out_device(bob, id).await,
        Err(DbError::NotFound)
    ));
    assert!(
        db.live_session(crate::TenantId::DEFAULT, on_laptop, alice)
            .await
            .expect("live")
            .is_some()
    );
}

#[db::test]
async fn visibility_decides_who_can_send_to_a_device(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let bob = db
        .create_user(crate::TenantId::DEFAULT, "bob", "x")
        .await
        .expect("bob")
        .id;
    let carol = db
        .create_user(crate::TenantId::DEFAULT, "carol", "x")
        .await
        .expect("carol")
        .id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");
    let can = async |viewer| db.can_send_to(viewer, alice, id).await.expect("can");

    assert_eq!(
        db.devices(alice).await.expect("devices")[0].visibility,
        DeviceVisibility::Owner
    );
    assert!(can(alice).await);
    assert!(!can(bob).await);

    db.set_device_visibility(alice, id, DeviceVisibility::Hidden, &[], None)
        .await
        .expect("hidden");
    assert!(!can(alice).await);
    assert!(!can(bob).await);

    let affected = db
        .set_device_visibility(alice, id, DeviceVisibility::Users, &[bob], None)
        .await
        .expect("users");
    assert_eq!(affected, vec![bob]);
    assert!(can(alice).await);
    assert!(can(bob).await);
    assert!(!can(carol).await);
    assert_eq!(db.device_viewers(alice).await.expect("viewers").len(), 1);

    db.set_device_visibility(alice, id, DeviceVisibility::Everyone, &[bob], None)
        .await
        .expect("everyone");
    assert!(can(carol).await);
    assert!(db.device_viewers(alice).await.expect("viewers").is_empty());

    let targets = db.transfer_targets(bob).await.expect("targets");
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].owner_name, "alice");
}

#[db::test]
async fn a_device_cannot_be_shown_to_its_owner_or_unknown_users(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let bob = db
        .create_user(crate::TenantId::DEFAULT, "bob", "x")
        .await
        .expect("bob")
        .id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");

    for viewers in [vec![alice], vec![UserId::new()]] {
        assert!(matches!(
            db.set_device_visibility(alice, id, DeviceVisibility::Users, &viewers, None)
                .await,
            Err(DbError::Invalid)
        ));
    }
    assert!(matches!(
        db.set_device_visibility(bob, id, DeviceVisibility::Everyone, &[], None)
            .await,
        Err(DbError::NotFound)
    ));
    assert_eq!(
        db.devices(alice).await.expect("devices")[0].visibility,
        DeviceVisibility::Owner
    );
}

#[db::test]
async fn devices_are_seen_and_shown_only_within_their_tenant(db: Db) {
    let other = crate::tenants::add_test_tenant(&db).await;
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let bob = db
        .create_user(crate::TenantId::DEFAULT, "bob", "x")
        .await
        .expect("bob")
        .id;
    let mallory = db
        .create_user(other, "mallory", "x")
        .await
        .expect("mallory")
        .id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");

    let affected = db
        .set_device_visibility(alice, id, DeviceVisibility::Everyone, &[], None)
        .await
        .expect("everyone");
    assert_eq!(affected, vec![bob]);
    assert!(
        db.transfer_targets(mallory)
            .await
            .expect("targets")
            .is_empty()
    );
    assert!(!db.can_send_to(mallory, alice, id).await.expect("can send"));
    assert!(db.can_send_to(bob, alice, id).await.expect("can send"));

    assert!(matches!(
        db.set_device_visibility(alice, id, DeviceVisibility::Users, &[mallory], None)
            .await,
        Err(DbError::Invalid)
    ));
    assert!(db.device_viewers(alice).await.expect("viewers").is_empty());
}

#[db::test]
async fn removing_a_device_forgets_it_and_its_sessions(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let bob = db
        .create_user(crate::TenantId::DEFAULT, "bob", "x")
        .await
        .expect("bob")
        .id;
    let (laptop, phone) = (Uuid::now_v7(), Uuid::now_v7());
    db.register_device(alice, device(laptop))
        .await
        .expect("laptop");
    db.register_device(alice, device(phone))
        .await
        .expect("phone");
    db.set_device_visibility(alice, laptop, DeviceVisibility::Users, &[bob], None)
        .await
        .expect("visible to bob");
    let on_laptop = session(&db, alice, Some(laptop)).await;

    let affected = db.remove_device(alice, laptop).await.expect("remove");

    assert_eq!(affected, vec![bob]);
    let devices = db.devices(alice).await.expect("devices");
    assert_eq!(
        devices.iter().map(|device| device.id).collect::<Vec<_>>(),
        vec![phone]
    );
    assert_eq!(
        db.live_session(crate::TenantId::DEFAULT, on_laptop, alice)
            .await
            .expect("session"),
        None
    );
    assert!(db.device_viewers(alice).await.expect("viewers").is_empty());
}

#[db::test]
async fn only_the_owner_can_remove_a_device(db: Db) {
    let alice = db
        .create_user(crate::TenantId::DEFAULT, "alice", "x")
        .await
        .expect("alice")
        .id;
    let bob = db
        .create_user(crate::TenantId::DEFAULT, "bob", "x")
        .await
        .expect("bob")
        .id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");

    assert!(matches!(
        db.remove_device(bob, id).await,
        Err(DbError::NotFound)
    ));
    assert_eq!(db.devices(alice).await.expect("devices").len(), 1);
}

async fn new_user(db: &Db, tenant: crate::TenantId, name: &str) -> UserId {
    db.create_user(tenant, name, "x").await.expect("user").id
}

async fn new_group(db: &Db, name: &str, members: &[UserId]) -> GroupId {
    let tenant = crate::TenantId::DEFAULT;
    let group = db.create_group(tenant, name).await.expect("group").id;
    for member in members {
        db.add_group_member(tenant, group, *member)
            .await
            .expect("member");
    }
    group
}

#[db::test]
async fn a_device_shown_to_a_group_follows_its_members(db: Db) {
    let tenant = crate::TenantId::DEFAULT;
    let alice = new_user(&db, tenant, "alice").await;
    let bob = new_user(&db, tenant, "bob").await;
    let carol = new_user(&db, tenant, "carol").await;
    let family = new_group(&db, "Family", &[alice, bob]).await;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");
    let can = async |viewer| db.can_send_to(viewer, alice, id).await.expect("can");

    let affected = db
        .set_device_visibility(
            alice,
            id,
            DeviceVisibility::Users,
            &[],
            Some(&[family, family]),
        )
        .await
        .expect("family");
    assert_eq!(affected, vec![bob]);
    assert!(can(alice).await);
    assert!(can(bob).await);
    assert!(!can(carol).await);
    assert_eq!(db.transfer_targets(bob).await.expect("targets").len(), 1);

    db.add_group_member(tenant, family, carol)
        .await
        .expect("join");
    db.remove_group_member(tenant, family, bob)
        .await
        .expect("leave");
    assert!(can(carol).await);
    assert!(!can(bob).await);

    let mut affected = db.delete_group(tenant, family).await.expect("delete");
    affected.sort_unstable_by_key(|user| user.0);
    assert_eq!(affected, vec![alice, carol]);
    assert!(can(alice).await);
    assert!(!can(carol).await);
    assert!(
        db.device_viewer_groups(alice)
            .await
            .expect("groups")
            .is_empty()
    );
}

#[db::test]
async fn the_groups_of_a_device_stay_until_replaced_or_no_longer_used(db: Db) {
    let tenant = crate::TenantId::DEFAULT;
    let alice = new_user(&db, tenant, "alice").await;
    let bob = new_user(&db, tenant, "bob").await;
    let carol = new_user(&db, tenant, "carol").await;
    let family = new_group(&db, "Family", &[bob]).await;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");
    let set = async |visibility, viewers: &[UserId], groups: Option<&[GroupId]>| {
        db.set_device_visibility(alice, id, visibility, viewers, groups)
            .await
            .expect("visibility")
    };
    let groups = async || db.device_viewer_groups(alice).await.expect("groups").len();

    set(DeviceVisibility::Users, &[], Some(&[family])).await;
    let affected = set(DeviceVisibility::Users, &[carol], None).await;
    assert_eq!(affected, vec![bob, carol]);
    assert_eq!(groups().await, 1);

    set(DeviceVisibility::Users, &[carol], Some(&[])).await;
    assert_eq!(groups().await, 0);

    set(DeviceVisibility::Users, &[], Some(&[family])).await;
    let affected = set(DeviceVisibility::Owner, &[], None).await;
    assert_eq!(affected, vec![bob]);
    assert_eq!(groups().await, 0);
}

#[db::test]
async fn a_device_is_not_shown_to_another_tenants_group(db: Db) {
    let other = crate::tenants::add_test_tenant(&db).await;
    let alice = new_user(&db, crate::TenantId::DEFAULT, "alice").await;
    let foreign = db.create_group(other, "Family").await.expect("group").id;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");

    for group in [foreign, GroupId::new()] {
        assert!(matches!(
            db.set_device_visibility(alice, id, DeviceVisibility::Users, &[], Some(&[group]))
                .await,
            Err(DbError::Invalid)
        ));
    }
    assert_eq!(
        db.devices(alice).await.expect("devices")[0].visibility,
        DeviceVisibility::Owner
    );
}

#[db::test]
async fn removing_a_device_tells_the_members_of_its_groups(db: Db) {
    let tenant = crate::TenantId::DEFAULT;
    let alice = new_user(&db, tenant, "alice").await;
    let bob = new_user(&db, tenant, "bob").await;
    let family = new_group(&db, "Family", &[alice, bob]).await;
    let id = Uuid::now_v7();
    db.register_device(alice, device(id))
        .await
        .expect("register");
    db.set_device_visibility(alice, id, DeviceVisibility::Users, &[], Some(&[family]))
        .await
        .expect("family");

    assert_eq!(
        db.remove_device(alice, id).await.expect("remove"),
        vec![bob]
    );
}

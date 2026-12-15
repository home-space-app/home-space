use protocol::{Account, Group, GroupId, UserRef};

pub const NAME_TAKEN: &str = "A group with this name already exists.";
pub const NAME_REQUIRED: &str = "Enter a group name.";

pub fn members_label(count: usize) -> String {
    match count {
        0 => "No members".to_owned(),
        1 => "1 member".to_owned(),
        count => format!("{count} members"),
    }
}

pub fn assignable_people(accounts: &[Account]) -> Vec<UserRef> {
    accounts
        .iter()
        .filter(|account| account.delete_at.is_none())
        .map(|account| UserRef {
            id: account.id,
            username: account.username.clone(),
        })
        .collect()
}

pub fn put_group(groups: &mut Vec<Group>, group: Group) {
    match groups.iter_mut().find(|slot| slot.id == group.id) {
        Some(slot) => *slot = group,
        None => {
            groups.push(group);
            groups.sort_by_key(|group| group.name.to_lowercase());
        }
    }
}

pub fn drop_group(groups: &mut Vec<Group>, id: GroupId) {
    groups.retain(|group| group.id != id);
}

pub fn matches_search(group: &Group, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || group.name.to_lowercase().contains(&query)
        || group
            .members
            .iter()
            .any(|member| member.username.to_lowercase().contains(&query))
}

#[cfg(test)]
mod tests {
    use protocol::{StorageUsage, UserId};
    use time::OffsetDateTime;
    use uuid::Uuid;

    use super::*;

    fn person(raw: u128, name: &str) -> UserRef {
        UserRef {
            id: UserId(Uuid::from_u128(raw)),
            username: name.to_owned(),
        }
    }

    fn group(raw: u128, name: &str, members: Vec<UserRef>) -> Group {
        Group {
            id: GroupId(Uuid::from_u128(raw)),
            name: name.to_owned(),
            created_at: OffsetDateTime::UNIX_EPOCH,
            members,
        }
    }

    fn account(raw: u128, name: &str, deleting: bool) -> Account {
        Account {
            id: UserId(Uuid::from_u128(raw)),
            username: name.to_owned(),
            is_admin: false,
            external: false,
            two_factor: false,
            factors: Vec::new(),
            created_at: OffsetDateTime::UNIX_EPOCH,
            disabled: deleting,
            quota_bytes: None,
            delete_at: deleting.then_some(OffsetDateTime::UNIX_EPOCH),
            usage: StorageUsage::default(),
            devices: 0,
            last_seen_at: None,
        }
    }

    fn names(groups: &[Group]) -> Vec<&str> {
        groups.iter().map(|group| group.name.as_str()).collect()
    }

    #[test]
    fn the_member_count_reads_naturally() {
        assert_eq!(members_label(0), "No members");
        assert_eq!(members_label(1), "1 member");
        assert_eq!(members_label(3), "3 members");
    }

    #[test]
    fn accounts_being_deleted_cannot_be_assigned() {
        let accounts = [account(1, "dana", false), account(2, "erin", true)];
        assert_eq!(assignable_people(&accounts), [person(1, "dana")]);
    }

    #[test]
    fn a_new_group_is_placed_by_name_and_a_known_one_is_replaced() {
        let mut groups = vec![group(1, "Family", Vec::new())];
        put_group(&mut groups, group(2, "book club", Vec::new()));
        assert_eq!(names(&groups), ["book club", "Family"]);

        put_group(&mut groups, group(1, "Family", vec![person(7, "dana")]));
        assert_eq!(names(&groups), ["book club", "Family"]);
        assert_eq!(groups[1].members, [person(7, "dana")]);

        drop_group(&mut groups, GroupId(Uuid::from_u128(2)));
        assert_eq!(names(&groups), ["Family"]);
    }

    #[test]
    fn a_group_is_found_by_its_name_or_a_members_name() {
        let family = group(1, "Family", vec![person(7, "Dana")]);
        assert!(matches_search(&family, ""));
        assert!(matches_search(&family, " fam "));
        assert!(matches_search(&family, "dan"));
        assert!(!matches_search(&family, "work"));
    }
}

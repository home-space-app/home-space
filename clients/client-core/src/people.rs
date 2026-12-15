use protocol::{GroupId, GroupRef, UserId, UserRef};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PersonKind {
    Group,
    User,
}

pub trait Pickable: Clone {
    type Id: Copy + PartialEq;

    fn id(&self) -> Self::Id;

    fn name(&self) -> &str;

    fn kind(&self) -> PersonKind;

    fn accessible_name(&self) -> String {
        match self.kind() {
            PersonKind::Group => format!("{} (group)", self.name()),
            PersonKind::User => self.name().to_owned(),
        }
    }
}

impl Pickable for UserRef {
    type Id = UserId;

    fn id(&self) -> UserId {
        self.id
    }

    fn name(&self) -> &str {
        &self.username
    }

    fn kind(&self) -> PersonKind {
        PersonKind::User
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RecipientId {
    Group(GroupId),
    User(UserId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recipient {
    Group(GroupRef),
    User(UserRef),
}

impl Pickable for Recipient {
    type Id = RecipientId;

    fn id(&self) -> RecipientId {
        match self {
            Self::Group(group) => RecipientId::Group(group.id),
            Self::User(user) => RecipientId::User(user.id),
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Group(group) => &group.name,
            Self::User(user) => &user.username,
        }
    }

    fn kind(&self) -> PersonKind {
        match self {
            Self::Group(_) => PersonKind::Group,
            Self::User(_) => PersonKind::User,
        }
    }
}

pub fn groups_then_users(groups: &[GroupRef], users: &[UserRef]) -> Vec<Recipient> {
    groups
        .iter()
        .cloned()
        .map(Recipient::Group)
        .chain(users.iter().cloned().map(Recipient::User))
        .collect()
}

pub fn matching<'a, P: Pickable>(people: &'a [P], query: &str) -> Vec<&'a P> {
    let query = query.trim().to_lowercase();
    people
        .iter()
        .filter(|person| query.is_empty() || person.name().to_lowercase().contains(&query))
        .collect()
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    fn user(raw: u128, name: &str) -> UserRef {
        UserRef {
            id: UserId(Uuid::from_u128(raw)),
            username: name.to_owned(),
        }
    }

    fn group(raw: u128, name: &str) -> GroupRef {
        GroupRef {
            id: GroupId(Uuid::from_u128(raw)),
            name: name.to_owned(),
        }
    }

    fn names<'a, P: Pickable>(people: &'a [P], query: &str) -> Vec<&'a str> {
        matching(people, query)
            .into_iter()
            .map(Pickable::name)
            .collect()
    }

    #[test]
    fn people_are_filtered_by_name_ignoring_case() {
        let users = [user(1, "dana"), user(2, "Alex"), user(3, "maria")];
        assert_eq!(names(&users, ""), ["dana", "Alex", "maria"]);
        assert_eq!(names(&users, "a"), ["dana", "Alex", "maria"]);
        assert_eq!(names(&users, " AL "), ["Alex"]);
        assert!(names(&users, "zed").is_empty());
    }

    #[test]
    fn groups_are_listed_before_users_and_searched_with_them() {
        let people = groups_then_users(
            &[group(1, "Family"), group(2, "Work")],
            &[user(1, "amy"), user(2, "fay")],
        );
        assert_eq!(names(&people, ""), ["Family", "Work", "amy", "fay"]);
        assert_eq!(names(&people, "fa"), ["Family", "fay"]);
    }

    #[test]
    fn a_group_is_told_from_a_user_with_the_same_id_and_name() {
        let people = groups_then_users(&[group(1, "sam")], &[user(1, "sam")]);
        assert_ne!(people[0].id(), people[1].id());
        assert_eq!(people[0].accessible_name(), "sam (group)");
        assert_eq!(people[1].accessible_name(), "sam");
    }
}

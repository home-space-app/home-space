use uuid::Uuid;

use db::UserId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Actor {
    pub user: UserId,
    pub device: Option<Uuid>,
}

impl Actor {
    pub fn new(user: UserId, device: Option<Uuid>) -> Self {
        Self { user, device }
    }

    pub fn user(user: UserId) -> Self {
        Self::new(user, None)
    }
}

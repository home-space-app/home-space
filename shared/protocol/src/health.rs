use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub status: String,
}

impl Health {
    pub const OK: &str = "ok";

    pub fn ok() -> Self {
        Self {
            status: Self::OK.to_owned(),
        }
    }

    pub fn is_ok(&self) -> bool {
        self.status == Self::OK
    }
}

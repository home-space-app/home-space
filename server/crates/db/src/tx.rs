use uuid::Uuid;

use crate::{Db, DbError, UserId, backend::DbTx};

pub struct Tx {
    pub(crate) conn: DbTx,
    pub(crate) owner: UserId,
    pub(crate) device: Option<Uuid>,
}

impl Db {
    pub async fn transaction(&self, owner: UserId) -> Result<Tx, DbError> {
        Ok(Tx {
            conn: self.begin().await?,
            owner,
            device: self.device,
        })
    }
}

impl Tx {
    pub fn owner(&self) -> UserId {
        self.owner
    }

    pub async fn commit(self) -> Result<(), DbError> {
        self.conn.commit().await
    }
}

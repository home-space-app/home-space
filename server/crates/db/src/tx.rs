use sqlx::{Postgres, Transaction};

use crate::{Db, DbError, UserId};

pub struct Tx {
    pub(crate) conn: Transaction<'static, Postgres>,
    pub(crate) owner: UserId,
}

impl Db {
    pub async fn transaction(&self, owner: UserId) -> Result<Tx, DbError> {
        Ok(Tx {
            conn: self.begin().await?,
            owner,
        })
    }
}

impl Tx {
    pub fn owner(&self) -> UserId {
        self.owner
    }

    pub async fn commit(self) -> Result<(), DbError> {
        self.conn.commit().await?;
        Ok(())
    }
}

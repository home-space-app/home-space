use time::OffsetDateTime;
use tokio::fs;

use auth::SharePasswords;
use db::{Db, Node, NodeId, NodeKind, SharedAccess, TenantId};
use files::{ArchiveEntry, NodeService};

use crate::ShareError;

#[derive(Clone, Debug)]
pub struct ShareService {
    pub(crate) db: Db,
    tenant: TenantId,
    pub(crate) passwords: SharePasswords,
    pub(crate) nodes: NodeService,
}

impl ShareService {
    pub fn new(db: Db, tenant: TenantId, passwords: SharePasswords, nodes: NodeService) -> Self {
        Self {
            db,
            tenant,
            passwords,
            nodes,
        }
    }

    pub(crate) fn tenant(&self) -> TenantId {
        self.tenant
    }

    pub(crate) async fn children(
        &self,
        share: &impl SharedAccess,
        parent: NodeId,
    ) -> Result<Vec<Node>, ShareError> {
        Ok(self.db.shared_children(share.root(), parent).await?)
    }

    pub(crate) async fn file(
        &self,
        share: &impl SharedAccess,
        id: NodeId,
    ) -> Result<(Node, fs::File), ShareError> {
        let root = share.root();
        let node = self.db.shared_node(root, id).await?;
        if node.kind != NodeKind::File {
            return Err(ShareError::NotFound);
        }
        Ok(self.nodes.download(root.owner_id, node.id).await?)
    }

    pub(crate) async fn archive(
        &self,
        share: &impl SharedAccess,
        folder: Option<NodeId>,
    ) -> Result<Vec<ArchiveEntry>, ShareError> {
        Ok(self.nodes.share_archive(share.root(), folder).await?)
    }
}

pub(crate) fn live<S: SharedAccess>(share: S) -> Result<S, ShareError> {
    if share.is_expired(OffsetDateTime::now_utc()) {
        Err(ShareError::Gone)
    } else {
        Ok(share)
    }
}

use uuid::Uuid;

use db::{Node, NodeId, Transfer, UserId};
use protocol::{ProtectionState, TransferState};

#[derive(Clone, Debug, PartialEq)]
pub enum DomainEvent {
    NodeCreated(Node),
    NodeUpdated(Node),
    NodeMoved(Node),
    NodeDeleted(Node),
    ContentChanged {
        owner: UserId,
        node: NodeId,
    },
    TrashChanged {
        owner: UserId,
    },
    DevicesChanged {
        user: UserId,
    },
    ProtectionChanged {
        owner: UserId,
        node: NodeId,
        state: Option<ProtectionState>,
    },
    TransferReady(Transfer),
    TransferChanged {
        id: Uuid,
        sender: UserId,
        recipient: UserId,
        state: TransferState,
    },
}

impl DomainEvent {
    pub fn transfer_changed(transfer: &Transfer) -> Self {
        Self::TransferChanged {
            id: transfer.id,
            sender: transfer.sender_id,
            recipient: transfer.recipient_id,
            state: transfer.state,
        }
    }
}

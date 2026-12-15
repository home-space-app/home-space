use db::{Node, OwnedShare, ReceivedShare, ShareGroup, ShareLink, ShareRecipient};

#[derive(Clone, Debug)]
pub struct ShareDetails {
    pub share: OwnedShare,
    pub items: Vec<Node>,
    pub recipients: Vec<ShareRecipient>,
    pub groups: Vec<ShareGroup>,
}

#[derive(Clone, Debug)]
pub struct ReceivedDetails {
    pub share: ReceivedShare,
    pub items: Vec<Node>,
}

#[derive(Clone, Debug)]
pub struct LinkView {
    pub link: ShareLink,
    pub items: Option<Vec<Node>>,
}

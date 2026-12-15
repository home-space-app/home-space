use std::collections::HashSet;

use uuid::Uuid;

use db::{
    GroupId, NewShareLink, NewUserShare, NodeId, OwnedShare, Patch, SharePermission, ShareUpdate,
    UserId,
};
use protocol::{CreateShare, UpdateShare};

use crate::{ShareDetails, ShareError, ShareService};

impl ShareService {
    pub async fn create(
        &self,
        owner: UserId,
        request: &CreateShare,
    ) -> Result<ShareDetails, ShareError> {
        let node_ids = unique(&request.node_ids);
        let is_link = request.recipients.is_empty() && request.groups.is_empty();
        let share = if is_link {
            self.create_link(owner, request, &node_ids).await?
        } else {
            let recipients = recipients(owner, &request.recipients)?;
            let new = NewUserShare {
                id: Uuid::now_v7(),
                expires_at: request.expires_at,
                recipients: &recipients,
                groups: &request.groups,
            };
            self.db.create_user_share(owner, new, &node_ids).await?
        };
        self.details(share).await
    }

    async fn create_link(
        &self,
        owner: UserId,
        request: &CreateShare,
        node_ids: &[NodeId],
    ) -> Result<OwnedShare, ShareError> {
        let password_hash = match request.password.as_deref() {
            Some(password) => Some(self.passwords.hash(password).await?),
            None => None,
        };
        let token = auth::new_share_token();
        let new = NewShareLink {
            id: Uuid::now_v7(),
            token: &token,
            password_hash: password_hash.as_deref(),
            permission: SharePermission::Read,
            expires_at: request.expires_at,
        };
        Ok(self
            .db
            .create_share_link(owner, new, node_ids)
            .await?
            .into())
    }

    pub async fn list(
        &self,
        owner: UserId,
        node: Option<NodeId>,
    ) -> Result<Vec<ShareDetails>, ShareError> {
        let shares = self.db.owned_shares(owner, node).await?;
        self.all_details(shares).await
    }

    pub async fn update(
        &self,
        owner: UserId,
        id: Uuid,
        request: &UpdateShare,
    ) -> Result<ShareDetails, ShareError> {
        let is_link = self.db.owned_share(owner, id).await?.token.is_some();
        if is_link && (request.recipients.is_some() || request.groups.is_some()) {
            return Err(ShareError::LinkWithRecipients);
        }
        if !is_link && !request.password.is_keep() {
            return Err(ShareError::PasswordForUsers);
        }
        let recipients = request
            .recipients
            .as_deref()
            .map(|named| recipients(owner, named))
            .transpose()?;
        if self
            .would_reach_nobody(id, recipients.as_deref(), request.groups.as_deref())
            .await?
        {
            return Err(ShareError::NoRecipients);
        }
        let password_hash = match &request.password {
            Patch::Set(password) => Patch::Set(self.passwords.hash(password).await?),
            Patch::Clear => Patch::Clear,
            Patch::Keep => Patch::Keep,
        };
        let update = ShareUpdate {
            password_hash: password_hash.as_ref().map(String::as_str),
            expires_at: request.expires_at,
            recipients: recipients.as_deref(),
            groups: request.groups.as_deref(),
        };
        let share = self.db.update_share(owner, id, update).await?;
        self.details(share).await
    }

    async fn would_reach_nobody(
        &self,
        id: Uuid,
        new_recipients: Option<&[UserId]>,
        new_groups: Option<&[GroupId]>,
    ) -> Result<bool, ShareError> {
        Ok(match (new_recipients, new_groups) {
            (None, None) => false,
            (Some(recipients), Some(groups)) => recipients.is_empty() && groups.is_empty(),
            (Some(recipients), None) => {
                recipients.is_empty() && self.db.share_groups(&[id]).await?.is_empty()
            }
            (None, Some(groups)) => {
                groups.is_empty() && self.db.share_recipients(&[id]).await?.is_empty()
            }
        })
    }

    pub async fn delete(&self, owner: UserId, id: Uuid) -> Result<(), ShareError> {
        Ok(self.db.delete_share(owner, id).await?)
    }

    async fn details(&self, share: OwnedShare) -> Result<ShareDetails, ShareError> {
        self.all_details(vec![share])
            .await?
            .pop()
            .ok_or(ShareError::NotFound)
    }

    async fn all_details(&self, shares: Vec<OwnedShare>) -> Result<Vec<ShareDetails>, ShareError> {
        let ids: Vec<Uuid> = shares.iter().map(|share| share.id).collect();
        let mut items = self.db.share_items(&ids).await?;
        let mut recipients = self.db.share_recipients(&ids).await?;
        let mut groups = self.db.share_groups(&ids).await?;
        Ok(shares
            .into_iter()
            .map(|share| ShareDetails {
                items: items.remove(&share.id).unwrap_or_default(),
                recipients: recipients.remove(&share.id).unwrap_or_default(),
                groups: groups.remove(&share.id).unwrap_or_default(),
                share,
            })
            .collect())
    }
}

fn unique<T: Copy + Eq + std::hash::Hash>(ids: &[T]) -> Vec<T> {
    let mut seen = HashSet::new();
    ids.iter().copied().filter(|id| seen.insert(*id)).collect()
}

fn recipients(owner: UserId, recipients: &[UserId]) -> Result<Vec<UserId>, ShareError> {
    let recipients = unique(recipients);
    if recipients.contains(&owner) {
        Err(ShareError::OwnRecipient)
    } else {
        Ok(recipients)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_items_are_shared_once_in_their_first_order() {
        let a = NodeId::new();
        let b = NodeId::new();
        assert_eq!(unique(&[a, b, a, b]), vec![a, b]);
    }

    #[test]
    fn a_share_is_never_for_its_owner() {
        let owner = UserId::new();
        assert!(matches!(
            recipients(owner, &[UserId::new(), owner]),
            Err(ShareError::OwnRecipient)
        ));
    }
}

use protocol::{CreateGroup, Group, GroupId, GroupRef, UserId, features, paths};

use crate::{ApiError, Client, client::expect_success};

impl Client {
    pub async fn groups(&self) -> Result<Vec<Group>, ApiError> {
        self.send_json(|| self.http().get(self.url(paths::ADMIN_GROUPS)))
            .await
    }

    pub async fn shareable_groups(&self) -> Result<Vec<GroupRef>, ApiError> {
        self.groups_for(features::GROUP_SHARES).await
    }

    pub async fn device_viewer_groups(&self) -> Result<Vec<GroupRef>, ApiError> {
        self.groups_for(features::DEVICE_GROUPS).await
    }

    async fn groups_for(&self, feature: &str) -> Result<Vec<GroupRef>, ApiError> {
        if !self.supports(feature) {
            return Ok(Vec::new());
        }
        self.send_json(|| self.http().get(self.url(paths::GROUPS)))
            .await
    }

    pub async fn create_group(&self, name: &str) -> Result<Group, ApiError> {
        let request = CreateGroup {
            name: name.to_owned(),
        };
        self.send_json(|| {
            self.http()
                .post(self.url(paths::ADMIN_GROUPS))
                .json(&request)
        })
        .await
    }

    pub async fn delete_group(&self, id: GroupId) -> Result<(), ApiError> {
        let response = self
            .send(|| self.http().delete(self.url(&paths::admin_group(id))))
            .await?;
        expect_success(response).await
    }

    pub async fn add_group_member(&self, id: GroupId, user: UserId) -> Result<Group, ApiError> {
        self.send_json(|| {
            self.http()
                .put(self.url(&paths::admin_group_member(id, user)))
        })
        .await
    }

    pub async fn remove_group_member(&self, id: GroupId, user: UserId) -> Result<Group, ApiError> {
        self.send_json(|| {
            self.http()
                .delete(self.url(&paths::admin_group_member(id, user)))
        })
        .await
    }
}

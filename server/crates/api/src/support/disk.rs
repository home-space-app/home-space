use crate::AppState;

pub(crate) async fn disk_space(state: &AppState) -> Option<protocol::DiskSpace> {
    state
        .files
        .store()
        .disk_space()
        .await
        .inspect_err(|err| tracing::warn!(error = %err, "reading disk space failed"))
        .ok()
        .flatten()
}

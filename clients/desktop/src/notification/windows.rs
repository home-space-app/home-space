pub async fn show(notice: &super::Notice) {
    crate::tray::notify(notice);
}

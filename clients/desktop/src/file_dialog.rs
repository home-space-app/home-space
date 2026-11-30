use iced::{Task, window};
use rfd::AsyncFileDialog;

pub fn over_window(
    build: impl FnOnce(AsyncFileDialog) -> AsyncFileDialog + Send + 'static,
) -> Task<AsyncFileDialog> {
    let mut build = Some(build);
    window::latest().then(move |id| match (id, build.take()) {
        (Some(id), Some(build)) => window::run(id, move |window| {
            build(AsyncFileDialog::new().set_parent(window))
        }),
        (None, Some(build)) => Task::done(build(AsyncFileDialog::new())),
        (_, None) => Task::none(),
    })
}

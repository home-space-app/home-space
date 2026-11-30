#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CatchUp {
    pub names_indexed: usize,
    pub content_queued: usize,
}

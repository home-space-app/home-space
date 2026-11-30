use std::io::{self, Read};

#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error("reading content failed: {0}")]
    Io(#[from] io::Error),
    #[error("unsupported or corrupt content: {0}")]
    Unsupported(String),
}

pub trait ContentProvider: Send + Sync + 'static {
    fn id(&self) -> &'static str;

    fn version(&self) -> u32;

    fn accepts(&self, mime: &str, name: &str) -> bool;

    fn extract(&self, reader: &mut dyn Read, limit: usize) -> Result<String, ExtractError>;
}

pub(crate) fn tag(provider: &dyn ContentProvider) -> String {
    format!("{}@{}", provider.id(), provider.version())
}

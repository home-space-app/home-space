use std::{fmt, sync::Arc};

use futures_util::future::{self, BoxFuture};

use crate::DomainEvent;

pub trait EventSink: Send + Sync + fmt::Debug {
    fn publish(&self, events: Vec<DomainEvent>) -> BoxFuture<'_, ()>;
}

#[derive(Clone, Debug)]
pub struct Events(Arc<dyn EventSink>);

impl Events {
    pub fn new(sink: impl EventSink + 'static) -> Self {
        Self(Arc::new(sink))
    }

    pub fn none() -> Self {
        Self::new(Discard)
    }

    pub async fn publish(&self, events: Vec<DomainEvent>) {
        if !events.is_empty() {
            self.0.publish(events).await;
        }
    }

    pub async fn publish_one(&self, event: DomainEvent) {
        self.publish(vec![event]).await;
    }
}

impl Default for Events {
    fn default() -> Self {
        Self::none()
    }
}

#[derive(Debug)]
struct Discard;

impl EventSink for Discard {
    fn publish(&self, _events: Vec<DomainEvent>) -> BoxFuture<'_, ()> {
        Box::pin(future::ready(()))
    }
}

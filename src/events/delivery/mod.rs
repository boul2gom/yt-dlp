//! Event delivery mechanisms.
//!
//! This module contains Rust hooks (feature: hooks) and HTTP webhooks (feature: webhooks).

#[cfg(feature = "hooks")]
pub mod hooks;
#[cfg(feature = "webhooks")]
pub mod webhooks;

#[cfg(any(feature = "hooks", feature = "webhooks"))]
use std::sync::Arc;

#[cfg(any(feature = "hooks", feature = "webhooks"))]
use tokio::sync::broadcast::{Receiver, error::RecvError};

#[cfg(any(feature = "hooks", feature = "webhooks"))]
use crate::events::DownloadEvent;

/// Returns the next event of the bus, or `None` once the bus is closed.
#[cfg(any(feature = "hooks", feature = "webhooks"))]
async fn next_event(events: &mut Receiver<Arc<DownloadEvent>>) -> Option<Arc<DownloadEvent>> {
    loop {
        match events.recv().await {
            Ok(event) => return Some(event),
            Err(RecvError::Lagged(missed)) => tracing::warn!(missed, "Event delivery lagged, some events were missed"),
            Err(RecvError::Closed) => return None,
        }
    }
}

/// Feeds the hooks with the events of the bus, until it is closed.
///
/// The hooks run one event at a time, in order. The events wait in a queue of their own, because
/// the bus drops the ones that a slow hook would leave there.
#[cfg(feature = "hooks")]
pub(crate) async fn forward_to_hooks(mut events: Receiver<Arc<DownloadEvent>>, registry: hooks::HookRegistry) {
    // shortcut: unbounded, so a hook always slower than the events uses more and more memory;
    // bound it if hooks ever subscribe to more than a few downloads' progress
    let (queue, mut waiting) = tokio::sync::mpsc::unbounded_channel::<Arc<DownloadEvent>>();
    let runner = registry.clone();
    tokio::spawn(async move {
        while let Some(event) = waiting.recv().await {
            runner.execute(&event).await;
        }
    });

    while let Some(event) = next_event(&mut events).await {
        if registry.is_interested_in(&event).await && queue.send(event).is_err() {
            return;
        }
    }
}

/// Feeds the webhooks with the events of the bus, until it is closed.
#[cfg(feature = "webhooks")]
pub(crate) async fn forward_to_webhooks(mut events: Receiver<Arc<DownloadEvent>>, delivery: webhooks::WebhookDelivery) {
    while let Some(event) = next_event(&mut events).await {
        delivery.process_event(&event).await;
    }
}

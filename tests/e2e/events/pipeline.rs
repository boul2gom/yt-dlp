use std::time::Duration;

use crate::common::fixtures;
use crate::helpers;

/// Subscribe to events, execute a download, and verify that events are emitted.
#[tokio::test]
async fn events_emitted_during_download() {
    let server = helpers::setup_e2e_server().await;
    let tmp = fixtures::temp_test_dir();
    let downloader = helpers::build_e2e_downloader(&server.uri(), tmp.path()).await;

    let rx = downloader.subscribe_events();

    // Trigger a download via the manager
    let url = format!("{}/media/small.bin", server.uri());
    let output = tmp.path().join("events_download.bin");
    let id = downloader.download_manager().enqueue(&url, &output, None).await;
    let _ = downloader.wait_for_download(id).await;

    // Collect emitted events
    let events = helpers::collect_events(rx, Duration::from_millis(500)).await;

    // Should have received at least a DownloadQueued event
    let has_queued = events
        .iter()
        .any(|e| matches!(e.as_ref(), yt_dlp::events::DownloadEvent::DownloadQueued { .. }));
    assert!(has_queued, "Should have received DownloadQueued event");
}

/// Verify that DownloadCompleted events contain the correct download_id.
#[tokio::test]
async fn completed_event_has_correct_id() {
    let server = helpers::setup_e2e_server().await;
    let tmp = fixtures::temp_test_dir();
    let downloader = helpers::build_e2e_downloader(&server.uri(), tmp.path()).await;

    let rx = downloader.subscribe_events();

    let url = format!("{}/media/small.bin", server.uri());
    let output = tmp.path().join("event_id_test.bin");
    let id = downloader.download_manager().enqueue(&url, &output, None).await;
    let _ = downloader.wait_for_download(id).await;

    let events = helpers::collect_events(rx, Duration::from_millis(500)).await;

    let completed = events.iter().find(|e| {
        matches!(
            e.as_ref(),
            yt_dlp::events::DownloadEvent::DownloadCompleted { download_id, .. } if *download_id == id
        )
    });
    assert!(
        completed.is_some(),
        "Should have DownloadCompleted with id={}, events: {:?}",
        id,
        events.iter().map(|e| e.event_type()).collect::<Vec<_>>()
    );
}

/// Verify the sequence: Queued → Started → (Progress)* → Completed.
#[tokio::test]
async fn event_sequence_order() {
    let server = helpers::setup_e2e_server().await;
    let tmp = fixtures::temp_test_dir();
    let downloader = helpers::build_e2e_downloader(&server.uri(), tmp.path()).await;

    let rx = downloader.subscribe_events();

    let url = format!("{}/media/small.bin", server.uri());
    let output = tmp.path().join("sequence.bin");
    let id = downloader.download_manager().enqueue(&url, &output, None).await;
    let _ = downloader.wait_for_download(id).await;

    let events = helpers::collect_events(rx, Duration::from_millis(500)).await;

    // Filter events for our download ID
    let our_events: Vec<&str> = events
        .iter()
        .filter_map(|e| match e.as_ref() {
            yt_dlp::events::DownloadEvent::DownloadQueued { download_id, .. } if *download_id == id => Some("Queued"),
            yt_dlp::events::DownloadEvent::DownloadStarted { download_id, .. } if *download_id == id => Some("Started"),
            yt_dlp::events::DownloadEvent::DownloadProgress { download_id, .. } if *download_id == id => {
                Some("Progress")
            }
            yt_dlp::events::DownloadEvent::DownloadCompleted { download_id, .. } if *download_id == id => {
                Some("Completed")
            }
            _ => None,
        })
        .collect();

    assert_eq!(our_events[..2], ["Queued", "Started"]);
    assert_eq!(our_events.last(), Some(&"Completed"));
    let middle = &our_events[2..our_events.len() - 1];
    assert!(middle.iter().all(|event| *event == "Progress"), "{our_events:?}");
}

/// Multiple subscribers receive the same events.
#[tokio::test]
async fn multiple_subscribers_receive_events() {
    let server = helpers::setup_e2e_server().await;
    let tmp = fixtures::temp_test_dir();
    let downloader = helpers::build_e2e_downloader(&server.uri(), tmp.path()).await;

    let rx1 = downloader.subscribe_events();
    let rx2 = downloader.subscribe_events();

    let url = format!("{}/media/small.bin", server.uri());
    let output = tmp.path().join("multi_sub.bin");
    let id = downloader.download_manager().enqueue(&url, &output, None).await;
    let _ = downloader.wait_for_download(id).await;

    let events1 = helpers::collect_events(rx1, Duration::from_millis(500)).await;
    let events2 = helpers::collect_events(rx2, Duration::from_millis(500)).await;

    // Both should have queued events
    let has_queued1 = events1
        .iter()
        .any(|e| matches!(e.as_ref(), yt_dlp::events::DownloadEvent::DownloadQueued { .. }));
    let has_queued2 = events2
        .iter()
        .any(|e| matches!(e.as_ref(), yt_dlp::events::DownloadEvent::DownloadQueued { .. }));

    assert!(has_queued1, "Subscriber 1 should receive DownloadQueued");
    assert!(has_queued2, "Subscriber 2 should receive DownloadQueued");
}

/// Event bus reports correct subscriber count.
#[tokio::test]
async fn event_subscriber_count_tracked() {
    let server = helpers::setup_e2e_server().await;
    let tmp = fixtures::temp_test_dir();
    let downloader = helpers::build_e2e_downloader(&server.uri(), tmp.path()).await;

    // Capture baseline — statistics tracker may already be subscribed
    let baseline = downloader.event_subscriber_count();

    let _rx1 = downloader.subscribe_events();
    assert_eq!(downloader.event_subscriber_count(), baseline + 1);

    let _rx2 = downloader.subscribe_events();
    assert_eq!(downloader.event_subscriber_count(), baseline + 2);

    drop(_rx1);
    // After dropping a receiver, the count decreases on next send.
    // But count may not immediately reflect drops in tokio broadcast.
}

/// Hooks and webhooks receive the events of the download manager.
#[cfg(all(feature = "hooks", feature = "webhooks"))]
#[tokio::test]
async fn hooks_and_webhooks_receive_the_end_of_a_download() {
    use yt_dlp::events::{DownloadEvent, EventFilter, EventHook, HookResult, WebhookConfig};

    #[derive(Clone)]
    struct CompletedHook(tokio::sync::mpsc::UnboundedSender<u64>);

    #[async_trait::async_trait]
    impl EventHook for CompletedHook {
        async fn on_event(&self, event: &DownloadEvent) -> HookResult {
            let _ = self.0.send(event.download_id().expect("not a download event"));
            Ok(())
        }

        fn filter(&self) -> EventFilter {
            EventFilter::only_completed()
        }
    }

    let server = helpers::setup_e2e_server().await;
    let tmp = fixtures::temp_test_dir();
    let mut downloader = helpers::build_e2e_downloader(&server.uri(), tmp.path()).await;
    let (sender, mut completed) = tokio::sync::mpsc::unbounded_channel();
    downloader.register_hook(CompletedHook(sender)).await;
    let webhook = WebhookConfig::new(format!("{}/hook", server.uri())).with_filter(EventFilter::only_completed());
    downloader.register_webhook(webhook).await;

    let url = format!("{}/media/small.bin", server.uri());
    let id = downloader
        .download_manager()
        .enqueue(&url, tmp.path().join("hook.bin"), None)
        .await;

    let deadline = Duration::from_secs(5);
    let hooked = tokio::time::timeout(deadline, completed.recv()).await;
    assert_eq!(hooked.expect("the hook was not called"), Some(id));
    let posted = async {
        loop {
            let requests = server.received_requests().await.expect("request recording is on");
            if let Some(request) = requests.iter().find(|r| r.url.path() == "/hook") {
                return request.body_json::<serde_json::Value>().expect("invalid payload");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let payload = tokio::time::timeout(deadline, posted)
        .await
        .expect("the webhook was not called");
    assert_eq!(payload["event_type"], "download_completed");
    assert_eq!(payload["download_id"], id);
}

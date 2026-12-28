use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use yt_dlp::download::manager::{DownloadManager, DownloadPriority, DownloadStatus, ManagerConfig};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

async fn setup_file_server() -> MockServer {
    let server = MockServer::start().await;
    let body = vec![0xCA; 4096]; // 4KB fake media

    Mock::given(method("GET"))
        .and(path("/file.mp4"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(body)
                .insert_header("Content-Type", "application/octet-stream"),
        )
        .mount(&server)
        .await;

    server
}

// ---------------------------------------------------------------------------
// Basic enqueue + completion
// ---------------------------------------------------------------------------

#[tokio::test]
async fn enqueue_and_wait_for_completion() {
    let server = setup_file_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let dest = dir.path().join("output.mp4");

    let manager = DownloadManager::new();
    let id = manager.enqueue(format!("{}/file.mp4", server.uri()), &dest, None).await;

    let status = manager.wait_for_completion(id).await;
    assert!(
        matches!(status, Some(DownloadStatus::Completed)),
        "expected Completed, got {:?}",
        status
    );

    // tokio::fs::File drop is async — give it a moment to close
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert!(dest.exists(), "downloaded file should exist");
    let content = std::fs::read(&dest).unwrap();
    assert!(!content.is_empty(), "downloaded file should not be empty");
}

// ---------------------------------------------------------------------------
// Status transitions
// ---------------------------------------------------------------------------

#[tokio::test]
async fn status_transitions() {
    let server = setup_file_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let dest = dir.path().join("status.mp4");

    let manager = DownloadManager::new();
    let id = manager.enqueue(format!("{}/file.mp4", server.uri()), &dest, None).await;

    // Should have a status (Queued initially, or already Downloading/Completed)
    let status = manager.get_status(id).await;
    assert!(status.is_some());

    // Wait for completion
    manager.wait_for_completion(id).await;
    let final_status = manager.get_status(id).await;
    assert!(
        matches!(final_status, Some(DownloadStatus::Completed)),
        "expected Completed, got {:?}",
        final_status
    );
}

// ---------------------------------------------------------------------------
// Progress callback
// ---------------------------------------------------------------------------

#[tokio::test]
async fn enqueue_with_progress_callback() {
    let server = setup_file_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let dest = dir.path().join("progress.mp4");

    let progress_called = Arc::new(AtomicU64::new(0));
    let pc = progress_called.clone();

    let manager = DownloadManager::new();
    let id = manager
        .enqueue_with_progress(
            format!("{}/file.mp4", server.uri()),
            &dest,
            None,
            move |_downloaded, _total| {
                pc.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await;

    manager.wait_for_completion(id).await;
    // Progress callback should have been called at least once
    assert!(progress_called.load(Ordering::SeqCst) >= 1);
}

// ---------------------------------------------------------------------------
// Cancellation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cancel_download() {
    let server = MockServer::start().await;
    // Slow response with delay to give us time to cancel
    let body = vec![0; 1024 * 1024]; // 1MB
    Mock::given(method("GET"))
        .and(path("/slow.mp4"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(body)
                .insert_header("Content-Type", "application/octet-stream")
                .set_delay(Duration::from_secs(5)),
        )
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().expect("tempdir failed");
    let dest = dir.path().join("cancel.mp4");

    let manager = DownloadManager::new();
    let id = manager.enqueue(format!("{}/slow.mp4", server.uri()), &dest, None).await;

    // Allow some time for task to start
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert!(manager.cancel(id).await);
    let status = manager.get_status(id).await;
    assert!(matches!(status, Some(DownloadStatus::Canceled)), "got {status:?}");
}

// ---------------------------------------------------------------------------
// Concurrent downloads
// ---------------------------------------------------------------------------

#[tokio::test]
async fn concurrent_downloads() {
    let server = setup_file_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");

    let config = ManagerConfig::default();
    let manager = DownloadManager::with_config(config);

    let mut ids = Vec::new();
    for i in 0..5u32 {
        let dest = dir.path().join(format!("concurrent_{i}.mp4"));
        let id = manager.enqueue(format!("{}/file.mp4", server.uri()), &dest, None).await;
        ids.push(id);
    }

    // Wait for all
    for id in &ids {
        manager.wait_for_completion(*id).await;
    }

    // All should be completed
    for id in &ids {
        let status = manager.get_status(*id).await;
        assert!(
            matches!(status, Some(DownloadStatus::Completed)),
            "download {id} expected Completed, got {:?}",
            status
        );
    }

    // All files should exist
    for i in 0..5u32 {
        let path = dir.path().join(format!("concurrent_{i}.mp4"));
        assert!(path.exists(), "file concurrent_{i}.mp4 should exist");
    }
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

#[tokio::test]
async fn config_getters() {
    let manager = DownloadManager::new();
    assert!(manager.parallel_segments() > 0);
    assert!(manager.segment_size() > 0);
    assert!(manager.retry_attempts() > 0);
}

// ---------------------------------------------------------------------------
// Cleanup finished
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cleanup_finished_forgets_the_download() {
    let server = setup_file_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");

    let manager = DownloadManager::new();
    let dest = dir.path().join("cleanup.mp4");
    let id = manager.enqueue(format!("{}/file.mp4", server.uri()), &dest, None).await;

    manager.wait_for_completion(id).await;
    manager.cleanup_finished().await;

    assert!(manager.get_status(id).await.is_none());
}

// ---------------------------------------------------------------------------
// With event bus
// ---------------------------------------------------------------------------

#[tokio::test]
async fn with_event_bus_emits_events() {
    let bus = yt_dlp::events::EventBus::with_default_capacity();
    let mut rx = bus.subscribe();

    let server = setup_file_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let dest = dir.path().join("events.mp4");

    let config = ManagerConfig::default();
    let manager = DownloadManager::with_config_and_event_bus(config, Some(bus));

    let id = manager.enqueue(format!("{}/file.mp4", server.uri()), &dest, None).await;

    manager.wait_for_completion(id).await;

    // Should have received at least queued and completed/started events
    let mut event_types = Vec::new();
    while let Ok(event) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
        if let Ok(ev) = event {
            event_types.push(ev.event_type().to_string());
        }
    }

    assert!(
        event_types.iter().any(|t| t == "download_queued"),
        "expected download_queued event, got: {:?}",
        event_types
    );
}

// ---------------------------------------------------------------------------
// Queue order
// ---------------------------------------------------------------------------

/// Delay that keeps the single download slot busy while the queue fills up.
const SLOT_BUSY: Duration = Duration::from_millis(500);

#[tokio::test]
async fn queue_starts_highest_priority_first_then_oldest() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(vec![0xCA; 16])
                .set_delay(SLOT_BUSY),
        )
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let manager = DownloadManager::with_config(ManagerConfig::builder().max_concurrent_downloads(1).build());

    let blocker = manager
        .enqueue(format!("{}/blocker", server.uri()), dir.path().join("blocker"), None)
        .await;
    while matches!(manager.get_status(blocker).await, Some(DownloadStatus::Queued)) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let queued = [
        ("low", DownloadPriority::Low),
        ("normal-1", DownloadPriority::Normal),
        ("normal-2", DownloadPriority::Normal),
        ("high", DownloadPriority::High),
        ("critical", DownloadPriority::Critical),
    ];
    let mut ids = Vec::new();
    for (name, priority) in queued {
        let url = format!("{}/{name}", server.uri());
        ids.push(manager.enqueue(url, dir.path().join(name), Some(priority)).await);
    }
    for id in ids {
        manager.wait_for_completion(id).await;
    }

    let mut started: Vec<String> = server
        .received_requests()
        .await
        .expect("request recording is on")
        .iter()
        .map(|request| request.url.path().trim_start_matches('/').to_string())
        .collect();
    started.dedup();
    assert_eq!(started, ["blocker", "critical", "high", "normal-1", "normal-2", "low"]);
}

// ---------------------------------------------------------------------------
// Waiters always return
// ---------------------------------------------------------------------------

const WAITER_DEADLINE: Duration = Duration::from_secs(5);

/// Cancels `id` while another task already waits for it, and returns what the waiter got.
async fn cancel_while_waiting(manager: Arc<DownloadManager>, id: u64) -> Option<DownloadStatus> {
    let waiter = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.wait_for_completion(id).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(manager.cancel(id).await, "the download should be cancelable");
    tokio::time::timeout(WAITER_DEADLINE, waiter)
        .await
        .expect("cancel must wake the waiter")
        .expect("waiter panicked")
}

#[tokio::test]
async fn cancel_wakes_waiters_of_running_and_queued_downloads() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(60)))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let config = ManagerConfig::builder().max_concurrent_downloads(1).build();
    let manager = Arc::new(DownloadManager::with_config(config));

    let running = manager.enqueue(server.uri(), dir.path().join("running"), None).await;
    let queued = manager.enqueue(server.uri(), dir.path().join("queued"), None).await;

    let status = cancel_while_waiting(Arc::clone(&manager), queued).await;
    assert!(matches!(status, Some(DownloadStatus::Canceled)), "got {status:?}");
    let status = cancel_while_waiting(Arc::clone(&manager), running).await;
    assert!(matches!(status, Some(DownloadStatus::Canceled)), "got {status:?}");
}

#[tokio::test]
async fn waiting_for_an_unknown_download_returns_none() {
    let manager = DownloadManager::new();
    let status = tokio::time::timeout(WAITER_DEADLINE, manager.wait_for_completion(42))
        .await
        .expect("an unknown ID must not block");
    assert!(status.is_none());
}

#[tokio::test]
async fn cancelling_an_unknown_id_does_not_affect_a_later_download() {
    let server = setup_file_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let manager = DownloadManager::new();
    let first = manager
        .enqueue(format!("{}/file.mp4", server.uri()), dir.path().join("1"), None)
        .await;
    assert!(!manager.cancel(first + 1).await);

    let next = manager
        .enqueue(format!("{}/file.mp4", server.uri()), dir.path().join("2"), None)
        .await;
    assert_eq!(next, first + 1);
    let status = tokio::time::timeout(WAITER_DEADLINE, manager.wait_for_completion(next))
        .await
        .expect("the later download must finish");
    assert!(matches!(status, Some(DownloadStatus::Completed)), "got {status:?}");
}

/// Waits for `id`, and fails instead of hanging.
async fn wait(manager: &DownloadManager, id: u64) -> Option<DownloadStatus> {
    tokio::time::timeout(WAITER_DEADLINE, manager.wait_for_completion(id))
        .await
        .expect("the waiter must return")
}

#[tokio::test]
async fn panicking_progress_callback_fails_the_download() {
    let server = setup_file_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let manager = DownloadManager::new();
    let url = format!("{}/file.mp4", server.uri());

    let id = manager
        .enqueue_with_progress(url, dir.path().join("1"), None, |_, _| panic!("user bug"))
        .await;

    let status = wait(&manager, id).await;
    assert!(matches!(status, Some(DownloadStatus::Failed { .. })), "got {status:?}");
}

#[tokio::test]
async fn automatic_cleanup_forgets_the_oldest_downloads_only() {
    let server = setup_file_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let manager = DownloadManager::with_config(ManagerConfig::builder().cleanup_threshold(50).build());
    let url = format!("{}/file.mp4", server.uri());

    for i in 0..100 {
        let id = manager.enqueue(&url, dir.path().join(i.to_string()), None).await;
        wait(&manager, id).await;
    }
    // The cleanup runs every 100 downloads
    let last = manager.enqueue(&url, dir.path().join("last"), None).await;
    wait(&manager, last).await;

    assert!(manager.get_status(0).await.is_none(), "the oldest is forgotten");
    assert!(matches!(manager.get_status(99).await, Some(DownloadStatus::Completed)));
}

// ---------------------------------------------------------------------------
// Shutdown
// ---------------------------------------------------------------------------

#[tokio::test]
async fn shutdown_cancels_active_queued_and_later_downloads() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(60)))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let manager = DownloadManager::with_config(ManagerConfig::builder().max_concurrent_downloads(1).build());
    let active = manager.enqueue(server.uri(), dir.path().join("active"), None).await;
    let queued = manager.enqueue(server.uri(), dir.path().join("queued"), None).await;
    while matches!(manager.get_status(active).await, Some(DownloadStatus::Queued)) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    manager.shutdown();
    let later = manager.enqueue(server.uri(), dir.path().join("later"), None).await;

    for id in [active, queued, later] {
        let status = wait(&manager, id).await;
        assert!(matches!(status, Some(DownloadStatus::Canceled)), "{id}: got {status:?}");
    }
}

#[tokio::test]
async fn dropping_the_manager_stops_its_queue() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(100)))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let manager = DownloadManager::with_config(ManagerConfig::builder().max_concurrent_downloads(1).build());
    for i in 0..10 {
        manager
            .enqueue(server.uri(), dir.path().join(i.to_string()), None)
            .await;
    }

    drop(manager);
    tokio::time::sleep(Duration::from_millis(500)).await;

    let requests = server.received_requests().await.expect("request recording is on").len();
    assert!(requests <= 1, "{requests} requests were sent");
}

#[tokio::test]
async fn download_waiting_for_its_start_time_frees_the_slot() {
    let server = setup_file_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let manager = DownloadManager::with_config(ManagerConfig::builder().max_concurrent_downloads(1).build());
    let url = format!("{}/file.mp4", server.uri());
    let in_an_hour = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock before 1970")
        .as_secs() as i64
        + 3600;

    manager
        .enqueue_with_all_options::<fn(u64, u64)>(&url, dir.path().join("1"), None, None, None, Some(in_an_hour))
        .await;
    let ready = manager.enqueue(&url, dir.path().join("2"), None).await;

    let status = wait(&manager, ready).await;
    assert!(matches!(status, Some(DownloadStatus::Completed)), "got {status:?}");
}

#[tokio::test]
async fn every_download_announces_its_end_even_when_cancelled_late() {
    let server = setup_file_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let bus = yt_dlp::events::EventBus::with_default_capacity();
    let mut events = bus.subscribe();
    let manager = DownloadManager::with_config_and_event_bus(ManagerConfig::default(), Some(bus));
    let url = format!("{}/file.mp4", server.uri());

    for i in 0..50 {
        let id = manager.enqueue(&url, dir.path().join(i.to_string()), None).await;
        while !matches!(manager.get_status(id).await, Some(DownloadStatus::Completed)) {
            tokio::task::yield_now().await;
        }
        assert!(!manager.cancel(id).await, "it had already completed");
    }

    let mut completed = 0;
    while let Ok(Ok(event)) = tokio::time::timeout(Duration::from_millis(500), events.recv()).await {
        completed += usize::from(event.event_type() == "download_completed");
    }
    assert_eq!(completed, 50);
}

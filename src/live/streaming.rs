//! Live HLS fragment streaming.
//!
//! Delivers the fragments of a live stream through a channel instead of writing them to a file.

use std::sync::Arc;

use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;

use super::core::{FragmentSink, LiveCore, LiveFragment, LiveStats};
use super::{LiveStreamConfig, hls};
use crate::error::Result;
use crate::events::DownloadEvent;

/// Channel capacity for streaming fragments.
const FRAGMENT_CHANNEL_CAPACITY: usize = 32;

/// Result stream type for live fragment delivery.
pub type LiveFragmentStream = ReceiverStream<Result<LiveFragment>>;

/// Streamer for live HLS fragments.
#[derive(Debug)]
pub struct LiveFragmentStreamer {
    /// Shared recording state and logic.
    core: LiveCore,
}

/// Sends the fragments to the consumer of the stream.
struct ChannelSink {
    video_id: String,
    sender: mpsc::Sender<Result<LiveFragment>>,
    cancellation_token: CancellationToken,
}

impl FragmentSink for ChannelSink {
    async fn write(&mut self, fragment: LiveFragment) -> Result<bool> {
        // A consumer that stopped reading must not prevent the cancellation
        let sent = self
            .cancellation_token
            .run_until_cancelled(self.sender.send(Ok(fragment)))
            .await;
        Ok(!matches!(sent, Some(Err(_))))
    }

    async fn flush(&mut self) -> Result<()> {
        Ok(())
    }

    fn progress_event(&self, stats: &LiveStats, bitrate_bps: f64) -> DownloadEvent {
        DownloadEvent::LiveStreamProgress {
            video_id: self.video_id.clone(),
            elapsed: stats.total_duration,
            bytes_received: stats.total_bytes,
            segments: stats.segments_downloaded,
            bitrate_bps,
        }
    }
}

impl LiveFragmentStreamer {
    /// Creates a new `LiveFragmentStreamer`.
    ///
    /// # Arguments
    ///
    /// * `config` - Common streaming configuration (URL, duration, events).
    /// * `client` - Shared HTTP client.
    ///
    /// # Returns
    ///
    /// A new [`LiveFragmentStreamer`] instance.
    pub fn new(config: LiveStreamConfig, client: Arc<reqwest::Client>) -> Self {
        Self {
            core: LiveCore {
                playlist_url: config.stream_url,
                video_id: config.video_id,
                quality: config.quality,
                max_duration: config.max_duration,
                cancellation_token: config.cancellation_token,
                client,
                event_bus: config.event_bus,
            },
        }
    }

    /// Starts streaming fragments from the live stream.
    ///
    /// Dropping the returned stream stops the download at the next fragment.
    ///
    /// # Errors
    ///
    /// Returns an error if the initial playlist cannot be fetched or parsed.
    pub async fn stream(&self) -> Result<LiveFragmentStream> {
        let core = self.core.clone();
        let first = hls::parse_media(&core.client, &core.playlist_url).await?;

        tracing::info!(
            url = core.playlist_url,
            video_id = core.video_id,
            max_duration = ?core.max_duration,
            "📥 Starting live streaming (reqwest)"
        );
        core.event_bus.emit_if_subscribed(DownloadEvent::LiveStreamStarted {
            video_id: core.video_id.clone(),
            url: core.playlist_url.clone(),
            quality: core.quality.clone(),
        });

        let (sender, receiver) = mpsc::channel(FRAGMENT_CHANNEL_CAPACITY);
        tokio::spawn(run_stream(core, first, sender));

        Ok(ReceiverStream::new(receiver))
    }
}

/// Feeds the channel until the live session stops, and announces the outcome.
async fn run_stream(core: LiveCore, first: hls::HlsPlaylist, sender: mpsc::Sender<Result<LiveFragment>>) {
    let mut sink = ChannelSink {
        video_id: core.video_id.clone(),
        sender: sender.clone(),
        cancellation_token: core.cancellation_token.clone(),
    };
    let (stats, outcome) = core.run(Some(first), &mut sink).await;
    let video_id = core.video_id;

    match outcome {
        Ok(reason) => {
            tracing::info!(
                video_id = video_id,
                total_bytes = stats.total_bytes,
                segments = stats.segments_downloaded,
                reason = reason.as_str(),
                "✅ Live streaming stopped"
            );
            core.event_bus.emit_if_subscribed(DownloadEvent::LiveStreamStopped {
                video_id,
                reason: reason.as_str().to_string(),
                total_bytes: stats.total_bytes,
                total_duration: stats.total_duration,
            });
        }
        Err(error) => {
            core.event_bus.emit_if_subscribed(DownloadEvent::LiveStreamFailed {
                video_id,
                error: error.to_string(),
            });
            let _ = sender.send(Err(error)).await;
        }
    }
}

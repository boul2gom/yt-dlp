//! Reqwest-based live recording implementation.
//!
//! Polls the HLS media playlist, downloads new segments, and appends them to the
//! output file. The loop stops on cancellation, stream end (`#EXT-X-ENDLIST`), or
//! when the configured maximum duration elapses.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::fs;
use tokio::io::{AsyncWriteExt, BufWriter};

use super::super::core::{FragmentSink, LiveCore, LiveFragment, LiveStats};
use super::super::{RecordingConfig, RecordingResult};
use crate::error::{Error, Result};
use crate::events::DownloadEvent;
use crate::events::types::RecordingMethod;
use crate::utils::fs::create_parent_dir;

/// Buffer capacity for the output file writer (64 KB).
const OUTPUT_BUFFER_CAPACITY: usize = 64 * 1024;

/// Reqwest-based live recorder.
///
/// Fetches HLS segments directly and appends them to a file.
#[derive(Debug)]
pub struct LiveRecorder {
    /// Shared recording state and logic.
    core: LiveCore,
    /// Destination file path.
    output_path: PathBuf,
}

/// Appends the fragments to the output file.
struct FileSink<'a> {
    recorder: &'a LiveRecorder,
    writer: BufWriter<fs::File>,
}

impl FragmentSink for FileSink<'_> {
    async fn write(&mut self, fragment: LiveFragment) -> Result<bool> {
        self.writer
            .write_all(&fragment.data)
            .await
            .map_err(|e| Error::io_with_path("writing segment", &self.recorder.output_path, e))?;
        Ok(true)
    }

    async fn flush(&mut self) -> Result<()> {
        self.writer
            .flush()
            .await
            .map_err(|e| Error::io_with_path("flushing output", &self.recorder.output_path, e))
    }

    fn progress_event(&self, stats: &LiveStats, bitrate_bps: f64) -> DownloadEvent {
        DownloadEvent::LiveRecordingProgress {
            video_id: self.recorder.core.video_id.clone(),
            elapsed: stats.total_duration,
            bytes_written: stats.total_bytes,
            segments: stats.segments_downloaded,
            bitrate_bps,
        }
    }
}

impl LiveRecorder {
    /// Creates a new `LiveRecorder`.
    ///
    /// # Arguments
    ///
    /// * `config` - Common recording configuration (URL, output, duration, events).
    /// * `client` - Shared HTTP client.
    ///
    /// # Returns
    ///
    /// A new [`LiveRecorder`] instance.
    pub fn new(config: RecordingConfig, client: Arc<reqwest::Client>) -> Self {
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
            output_path: config.output_path,
        }
    }

    /// Starts recording the live stream.
    ///
    /// Blocks until the recording is stopped via cancellation, duration limit,
    /// or stream end. A segment that cannot be fetched is skipped.
    ///
    /// # Errors
    ///
    /// Returns an error if the playlist cannot be read, the server stops answering, or the file
    /// cannot be written. What was recorded until then stays in the output file.
    ///
    /// # Returns
    ///
    /// A [`RecordingResult`] with recording statistics.
    pub async fn record(&self) -> Result<RecordingResult> {
        tracing::info!(
            url = self.core.playlist_url,
            video_id = self.core.video_id,
            max_duration = ?self.core.max_duration,
            "📥 Starting live recording (reqwest)"
        );
        self.core
            .event_bus
            .emit_if_subscribed(DownloadEvent::LiveRecordingStarted {
                video_id: self.core.video_id.clone(),
                url: self.core.playlist_url.clone(),
                quality: self.core.quality.clone(),
                method: RecordingMethod::Native,
            });

        let result = self.record_to_file().await;
        if let Err(error) = &result {
            self.core
                .event_bus
                .emit_if_subscribed(DownloadEvent::LiveRecordingFailed {
                    video_id: self.core.video_id.clone(),
                    error: error.to_string(),
                });
        }
        result
    }

    async fn record_to_file(&self) -> Result<RecordingResult> {
        create_parent_dir(&self.output_path).await?;
        let file = fs::File::create(&self.output_path)
            .await
            .map_err(|e| Error::io_with_path("creating recording output", &self.output_path, e))?;
        let mut sink = FileSink {
            recorder: self,
            writer: BufWriter::with_capacity(OUTPUT_BUFFER_CAPACITY, file),
        };

        let (stats, outcome) = self.core.run(None, &mut sink).await;
        let reason = outcome?.as_str();

        tracing::info!(
            video_id = self.core.video_id,
            total_bytes = stats.total_bytes,
            segments = stats.segments_downloaded,
            duration = ?stats.total_duration,
            reason = reason,
            "✅ Live recording stopped"
        );
        self.core
            .event_bus
            .emit_if_subscribed(DownloadEvent::LiveRecordingStopped {
                video_id: self.core.video_id.clone(),
                reason: reason.to_string(),
                output_path: self.output_path.clone(),
                total_bytes: stats.total_bytes,
                total_duration: stats.total_duration,
            });

        Ok(RecordingResult {
            output_path: self.output_path.clone(),
            total_bytes: stats.total_bytes,
            total_duration: stats.total_duration,
            segments_downloaded: stats.segments_downloaded,
        })
    }
}

impl fmt::Display for LiveRecorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "LiveRecorder(video_id={}, quality={}, output={})",
            self.core.video_id,
            self.core.quality,
            self.output_path.display()
        )
    }
}

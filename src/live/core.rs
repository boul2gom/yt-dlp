//! Shared infrastructure for live recording and streaming.
//!
//! [`LiveCore::run`] polls the media playlist and hands every new fragment, in order, to a
//! [`FragmentSink`]: a file for the recorder, a channel for the streamer.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::{self, Instant};
use tokio_util::sync::CancellationToken;

use super::hls::{self, HlsPlaylist, HlsSegment};
use crate::error::{Error, Result};
use crate::events::{DownloadEvent, EventBus};
use crate::utils::retry::RetryPolicy;

/// Progress throttle interval to avoid flooding the event bus.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(50);

/// Maximum number of attempts per segment fetch.
const SEGMENT_ATTEMPTS: u32 = 3;

/// Delay between segment fetch attempts.
const SEGMENT_RETRY_DELAY: Duration = Duration::from_millis(500);

/// Bounds of the delay between two playlist polls, normally half the target duration.
const POLL_INTERVAL_SECS: (f64, f64) = (1.0, 30.0);

/// Number of playlists or segments that may fail in a row before the stream is considered lost.
const MAX_CONSECUTIVE_FAILURES: u32 = 10;

/// A single live fragment downloaded from an HLS stream.
#[derive(Debug, Clone)]
pub struct LiveFragment {
    /// The segment sequence number.
    pub sequence: u64,
    /// The segment duration.
    pub duration: Duration,
    /// The absolute URL for the fragment.
    pub url: String,
    /// The fragment bytes, preceded by the initialization section when it changes.
    pub data: Vec<u8>,
}

/// Shared state for live recording and streaming.
#[derive(Debug, Clone)]
pub(super) struct LiveCore {
    /// The URL of the HLS media playlist to poll.
    pub(super) playlist_url: String,
    /// The video ID (for event emission).
    pub(super) video_id: String,
    /// Quality label for event metadata.
    pub(super) quality: String,
    /// Optional maximum recording duration.
    pub(super) max_duration: Option<Duration>,
    /// Cancellation token for graceful stop.
    pub(super) cancellation_token: CancellationToken,
    /// Shared HTTP client.
    pub(super) client: Arc<reqwest::Client>,
    /// The event bus for emitting recording events.
    pub(super) event_bus: EventBus,
}

/// Destination of the downloaded fragments.
pub(super) trait FragmentSink {
    /// Takes a fragment. Returns `false` when no more is wanted.
    fn write(&mut self, fragment: LiveFragment) -> impl Future<Output = Result<bool>> + Send;

    /// Called once all the fragments known so far are written.
    fn flush(&mut self) -> impl Future<Output = Result<()>> + Send;

    /// Builds the progress event of this engine.
    fn progress_event(&self, stats: &LiveStats, bitrate_bps: f64) -> DownloadEvent;
}

/// Metrics of a live session.
#[derive(Debug, Clone, Default)]
pub(super) struct LiveStats {
    pub(super) total_bytes: u64,
    /// Time since the session started.
    pub(super) elapsed: Duration,
    /// Duration of the media received.
    pub(super) media_duration: Duration,
    pub(super) segments_downloaded: u64,
}

/// Why a live session stopped without an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StopReason {
    Cancelled,
    MaxDuration,
    StreamEnded,
    ConsumerGone,
}

impl StopReason {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::MaxDuration => "max duration reached",
            Self::StreamEnded => "stream ended",
            Self::ConsumerGone => "consumer dropped the stream",
        }
    }
}

/// Position in the stream and state of the current session.
struct Session {
    start: Instant,
    stats: LiveStats,
    last_progress: Instant,
    /// Sequence number of the newest segment handled.
    last_sequence: Option<u64>,
    /// Initialization section already handed to the sink.
    current_init: Option<String>,
    consecutive_failures: u32,
}

impl LiveCore {
    /// Downloads the stream until it ends, is cancelled or reaches the maximum duration.
    ///
    /// A segment that cannot be fetched is skipped: a gap is better than losing what follows.
    ///
    /// # Arguments
    ///
    /// * `first` - The media playlist, if already fetched.
    /// * `sink` - Receives the fragments in order.
    ///
    /// # Returns
    ///
    /// The metrics, also available after a failure, and why the session stopped.
    pub(super) async fn run<S: FragmentSink>(
        &self,
        first: Option<HlsPlaylist>,
        sink: &mut S,
    ) -> (LiveStats, Result<StopReason>) {
        let start = Instant::now();
        let mut session = Session {
            start,
            stats: LiveStats::default(),
            last_progress: start,
            last_sequence: None,
            current_init: None,
            consecutive_failures: 0,
        };

        let mut outcome = self.poll(first, sink, &mut session).await;
        if let Err(e) = sink.flush().await {
            outcome = outcome.and(Err(e));
        }
        session.stats.elapsed = start.elapsed();
        (session.stats, outcome)
    }

    async fn poll<S: FragmentSink>(
        &self,
        first: Option<HlsPlaylist>,
        sink: &mut S,
        session: &mut Session,
    ) -> Result<StopReason> {
        let deadline = self.max_duration.and_then(|max| session.start.checked_add(max));
        let mut playlist = match first {
            Some(playlist) => playlist,
            None => {
                let fetch = hls::parse_media(&self.client, &self.playlist_url);
                match self.unless_stopped(deadline, fetch).await {
                    Ok(playlist) => playlist?,
                    Err(reason) => return Ok(reason),
                }
            }
        };

        loop {
            if let Some(reason) = self.process_segments(&playlist, deadline, sink, session).await? {
                return Ok(reason);
            }
            sink.flush().await?;
            self.emit_progress(sink, session);
            if playlist.is_endlist {
                return Ok(StopReason::StreamEnded);
            }

            let (shortest, longest) = POLL_INTERVAL_SECS;
            let interval = (playlist.target_duration / 2.0).clamp(shortest, longest);
            let next = async {
                time::sleep(Duration::from_secs_f64(interval)).await;
                hls::parse_media(&self.client, &self.playlist_url).await
            };
            match self.unless_stopped(deadline, next).await {
                Err(reason) => return Ok(reason),
                Ok(Ok(new)) => playlist = new,
                Ok(Err(e)) => session.record_failure(e)?,
            }
        }
    }

    /// Hands the segments not seen yet to the sink.
    async fn process_segments<S: FragmentSink>(
        &self,
        playlist: &HlsPlaylist,
        deadline: Option<Instant>,
        sink: &mut S,
        session: &mut Session,
    ) -> Result<Option<StopReason>> {
        // Far behind what was already seen: the broadcaster restarted its numbering
        let newest = playlist.segments.last().map_or(0, |s| s.sequence);
        let window = playlist.segments.len() as u64;
        if session
            .last_sequence
            .is_some_and(|last| newest.saturating_add(window) < last)
        {
            session.last_sequence = None;
        }

        for segment in &playlist.segments {
            if session.last_sequence.is_some_and(|last| segment.sequence <= last) {
                continue;
            }

            let fetch = self.fetch_fragment(segment, session.current_init.as_deref());
            let fragment = match self.unless_stopped(deadline, fetch).await {
                Err(reason) => return Ok(Some(reason)),
                Ok(fragment) => fragment,
            };
            session.last_sequence = Some(segment.sequence);

            let fragment = match fragment {
                Ok(fragment) => fragment,
                Err(e) => {
                    session.record_failure(e)?;
                    continue;
                }
            };
            session.consecutive_failures = 0;
            session.current_init.clone_from(&segment.init_url);
            let size = fragment.data.len() as u64;
            let duration = fragment.duration;
            if !sink.write(fragment).await? {
                return Ok(Some(StopReason::ConsumerGone));
            }
            session.stats.total_bytes += size;
            session.stats.segments_downloaded += 1;
            session.stats.media_duration += duration;
            // The playlist starts in the past: several segments come at once at first
            if self.max_duration.is_some_and(|max| session.stats.media_duration >= max) {
                return Ok(Some(StopReason::MaxDuration));
            }
        }

        Ok(None)
    }

    /// Runs `operation` unless the session has to stop first.
    async fn unless_stopped<T>(
        &self,
        deadline: Option<Instant>,
        operation: impl Future<Output = T>,
    ) -> std::result::Result<T, StopReason> {
        let deadline_reached = async {
            match deadline {
                Some(deadline) => time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };

        tokio::select! {
            biased;
            _ = self.cancellation_token.cancelled() => Err(StopReason::Cancelled),
            _ = deadline_reached => Err(StopReason::MaxDuration),
            result = operation => Ok(result),
        }
    }

    /// Fetches a segment, preceded by its initialization section unless it is `current_init`.
    async fn fetch_fragment(&self, segment: &HlsSegment, current_init: Option<&str>) -> Result<LiveFragment> {
        let mut data = match segment.init_url.as_deref() {
            Some(init_url) if current_init != Some(init_url) => self.fetch_bytes(init_url).await?,
            _ => Vec::new(),
        };
        data.extend(self.fetch_bytes(&segment.url).await?);

        Ok(LiveFragment {
            sequence: segment.sequence,
            // The playlist may contain anything, including a negative duration
            duration: Duration::try_from_secs_f64(segment.duration).unwrap_or_default(),
            url: segment.url.clone(),
            data,
        })
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>> {
        let policy = RetryPolicy::builder()
            .max_attempts(SEGMENT_ATTEMPTS)
            .initial_delay(SEGMENT_RETRY_DELAY)
            .backoff_factor(1.0)
            .build();
        let fetch = || async {
            let response = self.client.get(url).send().await?.error_for_status()?;
            response.bytes().await
        };

        policy
            .execute(fetch)
            .await
            .map(|bytes| bytes.to_vec())
            .map_err(|e| Error::http(url, "fetching HLS segment", e))
    }

    fn emit_progress<S: FragmentSink>(&self, sink: &S, session: &mut Session) {
        if session.last_progress.elapsed() < PROGRESS_INTERVAL {
            return;
        }
        session.last_progress = Instant::now();
        session.stats.elapsed = session.start.elapsed();
        let bitrate_bps = session.stats.total_bytes as f64 * 8.0 / session.stats.elapsed.as_secs_f64();
        self.event_bus
            .emit_if_subscribed(sink.progress_event(&session.stats, bitrate_bps));
    }
}

impl Session {
    /// Notes a failed playlist or segment, and gives it back once there are too many in a row.
    fn record_failure(&mut self, error: Error) -> Result<()> {
        self.consecutive_failures += 1;
        if self.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
            return Err(error);
        }
        tracing::warn!(
            error = %error,
            consecutive_failures = self.consecutive_failures,
            "Live playlist or segment skipped"
        );
        Ok(())
    }
}

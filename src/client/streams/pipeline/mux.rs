//! Production of an output file from remote streams.
//!
//! Every download of a playable video goes through [`Downloader::download_and_mux`]: selected
//! streams are fetched next to the output, then combined by a single FFmpeg pass.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use super::transfer::TransferOptions;
use crate::Downloader;
use crate::client::streams::selection::VideoSelection;
use crate::download::DownloadPriority;
use crate::download::types::ProgressCallback;
use crate::error::{Error, Result};
use crate::events::{DownloadEvent, PostProcessOperation};
use crate::executor::{FfmpegArgs, run_ffmpeg_with_tempfile};
use crate::metadata::MetadataManager;
use crate::model::Video;
use crate::model::format::{Format, FormatType};
use crate::model::selector::{AudioCodecPreference, AudioQuality, VideoCodecPreference, VideoQuality};
use crate::utils::fs::{TempFileGuard, create_temp_path};
use crate::utils::{create_parent_dir, try_extension, try_path_str};

/// Remote streams to turn into an output file.
pub(crate) struct MuxRequest<'a> {
    /// The video whose metadata and chapters are embedded.
    pub(crate) video: Option<&'a Video>,
    pub(crate) video_format: &'a Format,
    /// `None` when `video_format` also holds the sound, or when there is none.
    pub(crate) audio_format: Option<&'a Format>,
    /// Part of the video to keep, in seconds.
    pub(crate) clip: Option<(f64, f64)>,
    pub(crate) priority: DownloadPriority,
    pub(crate) on_progress: Option<Box<dyn Fn(f64) + Send + Sync>>,
}

/// Local files to combine.
pub(crate) struct MuxInputs<'a> {
    pub(crate) video_path: &'a Path,
    pub(crate) audio_path: Option<&'a Path>,
    /// Codec of the sound, wherever it is. Guessed from the file extension when unknown.
    pub(crate) audio_codec: Option<&'a str>,
    pub(crate) metadata: Option<&'a Video>,
    pub(crate) clip: Option<(f64, f64)>,
}

impl Downloader {
    /// Downloads the requested streams and combines them into `output`.
    ///
    /// The output only appears once complete.
    ///
    /// # Errors
    ///
    /// Returns an error if a stream cannot be downloaded or FFmpeg fails.
    pub(crate) async fn download_and_mux(&self, request: MuxRequest<'_>, output: &Path) -> Result<()> {
        create_parent_dir(output).await?;

        let tracker = request.on_progress.map(|cb| Arc::new(DualProgressTracker::new(cb)));
        let on_video = tracker.clone().map(|tracker| {
            Arc::new(move |downloaded, total| tracker.on_video_progress(downloaded, total)) as ProgressCallback
        });
        let on_audio = tracker.clone().map(|tracker| {
            Arc::new(move |downloaded, total| tracker.on_audio_progress(downloaded, total)) as ProgressCallback
        });
        let options = |on_progress| TransferOptions {
            priority: request.priority,
            on_progress,
            available_at: request.video.and_then(|video| video.available_at),
            page_url: request.video.and_then(|video| video.webpage_url.clone()),
            #[cfg(cache)]
            is_temporary: true,
        };

        let video_format = request.video_format;
        let video_file = temp_stream(output, video_format);
        let audio_file = request.audio_format.map(|format| (format, temp_stream(output, format)));
        let fetch_video = self.fetch_stream(video_format, video_file.path(), request.clip, options(on_video));
        let fetch_audio = async {
            match &audio_file {
                Some((format, file)) => {
                    self.fetch_stream(format, file.path(), request.clip, options(on_audio))
                        .await
                }
                None => Ok(()),
            }
        };
        tokio::try_join!(fetch_video, fetch_audio)?;

        let inputs = MuxInputs {
            video_path: video_file.path(),
            audio_path: audio_file.as_ref().map(|(_, file)| file.path()),
            audio_codec: request
                .audio_format
                .unwrap_or(video_format)
                .codec_info
                .audio_codec
                .as_deref(),
            metadata: request.video,
            clip: request.clip,
        };
        self.mux(inputs, output).await?;

        if let Some(tracker) = tracker {
            tracker.finish();
        }
        Ok(())
    }

    /// Fetches a format, or only the part of it around `clip` when its container allows it.
    pub(crate) async fn fetch_stream(
        &self,
        format: &Format,
        path: &Path,
        clip: Option<(f64, f64)>,
        options: TransferOptions,
    ) -> Result<()> {
        let mut fresh = None;
        if let Some(clip) = clip {
            let mut result = self.fetch_clip(format, path, clip, options.clone()).await;
            fresh = self.refreshed_format(&result, format, options.page_url.clone()).await;
            if let Some(fresh) = &fresh {
                result = self.fetch_clip(fresh, path, clip, options.clone()).await;
            }
            match result {
                Ok(()) => return Ok(()),
                Err(e @ Error::DownloadCancelled { .. }) => return Err(e),
                Err(e) => tracing::warn!(
                    format_id = format.format_id,
                    error = %e,
                    "Partial download unavailable for this format, downloading it whole"
                ),
            }
        }
        #[cfg(cache)]
        let options = TransferOptions {
            is_temporary: true,
            ..options
        };
        self.fetch_format(fresh.as_ref().unwrap_or(format), path, options).await
    }

    /// Combines local files into `output`, and announces it on the event bus.
    ///
    /// # Errors
    ///
    /// Returns an error if a path is not valid UTF-8 or FFmpeg fails.
    pub(crate) async fn mux(&self, inputs: MuxInputs<'_>, output: &Path) -> Result<()> {
        let input_path = inputs.audio_path.unwrap_or(inputs.video_path).to_path_buf();
        let operation = PostProcessOperation::CombineStreams {
            audio_path: input_path.clone(),
            video_path: inputs.video_path.to_path_buf(),
        };
        let start = Instant::now();
        self.emit_event(DownloadEvent::PostProcessStarted {
            input_path: input_path.clone(),
            operation: operation.clone(),
        });

        let result = self.run_mux(inputs, output).await;
        self.emit_event(match &result {
            Ok(()) => DownloadEvent::PostProcessCompleted {
                input_path,
                output_path: output.to_path_buf(),
                operation,
                duration: start.elapsed(),
            },
            Err(e) => DownloadEvent::PostProcessFailed {
                input_path,
                operation,
                error: e.to_string(),
            },
        });
        result
    }

    async fn run_mux(&self, inputs: MuxInputs<'_>, output: &Path) -> Result<()> {
        // Embedding the metadata is optional: a failure must not lose the download
        let metadata_file = inputs.metadata.and_then(|video| {
            MetadataManager::create_combined_metadata_file(video)
                .inspect_err(|e| tracing::warn!(error = %e, "Failed to build metadata file"))
                .ok()
        });

        let mut args = clip_input(FfmpegArgs::new(), inputs.video_path, inputs.clip)?;
        if let Some(audio_path) = inputs.audio_path {
            args = clip_input(args, audio_path, inputs.clip)?;
        }
        let audio_input = if inputs.audio_path.is_some() { "1:a:0" } else { "0:a:0?" };
        let metadata_input = if inputs.audio_path.is_some() { "2" } else { "1" };
        if let Some(file) = &metadata_file {
            args = args.input(try_path_str(file.path())?);
        }

        args = args.args(["-map", "0:v:0", "-map", audio_input]);
        if metadata_file.is_some() {
            args = args.args(["-map_metadata", metadata_input]);
        }
        args = match inputs.clip {
            // The chapters are those of the whole video
            Some((start, end)) => args.args(["-t", &format!("{:.3}", end - start), "-map_chapters", "-1"]),
            None if metadata_file.is_some() => args.args(["-map_chapters", metadata_input]),
            None => args,
        };

        let extension = try_extension(output)?;
        let audio_source = inputs.audio_path.unwrap_or(inputs.video_path);
        let audio_codec = audio_codec_for_mux(audio_source, &extension, inputs.audio_codec);
        args = args.args(["-c:v", "copy", "-c:a", audio_codec]);

        run_ffmpeg_with_tempfile(&self.libraries.ffmpeg, output, &extension, args, self.timeout).await
    }
}

/// Selects the streams to put in `output`.
///
/// Without explicit codec, those that its container accepts are preferred, to avoid re-encoding.
/// A site that only offers sound and image together, or no sound, yields a single format.
///
/// # Errors
///
/// Returns [`Error::FormatNotAvailable`] if the video has no usable image.
pub(crate) fn select_streams<'a>(
    video: &'a Video,
    output: &Path,
    (video_quality, video_codec): (VideoQuality, VideoCodecPreference),
    (audio_quality, audio_codec): (AudioQuality, AudioCodecPreference),
) -> Result<(&'a Format, Option<&'a Format>)> {
    let extension = output.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let video_codec = match (video_codec, extension.as_str()) {
        (VideoCodecPreference::Any, "webm") => VideoCodecPreference::VP9,
        (codec, _) => codec,
    };
    let audio_codec = match (audio_codec, extension.as_str()) {
        (AudioCodecPreference::Any, "mp4" | "m4a" | "m4v" | "mov") => AudioCodecPreference::AAC,
        (AudioCodecPreference::Any, "webm") => AudioCodecPreference::Opus,
        (codec, _) => codec,
    };

    let video_format = video.select_video_format(video_quality, video_codec.clone());
    let audio_format = video.select_audio_format(audio_quality, audio_codec);
    if let (Some(video_format), Some(audio_format)) = (video_format, audio_format) {
        return Ok((video_format, Some(audio_format)));
    }

    video
        .select_combined_format(video_quality, video_codec)
        .or(video_format)
        .map(|format| (format, None))
        .ok_or_else(|| Error::FormatNotAvailable {
            video_id: video.id.clone(),
            format_type: FormatType::Video,
            available_formats: video.formats.iter().map(|f| f.format_id.clone()).collect(),
        })
}

/// Temporary file for a stream, next to the output so that both are on the same filesystem.
pub(crate) fn temp_stream(output: &Path, format: &Format) -> TempFileGuard {
    TempFileGuard::new(create_temp_path(output, format.download_info.ext.as_str()))
}

/// Adds an input, read from the start of `clip` if there is one.
///
/// Seeking in the input rather than in the output keeps the keyframe before the start, without
/// which the first seconds of a copied video cannot be decoded. The timestamp is absolute because
/// a partial download keeps the timestamps of the whole file, and `ignidx` ignores the seek index
/// of the file, whose offsets no longer match.
// shortcut: a whole file that does not start at 0 (MPEG-TS) is cut slightly off, read its start time if it matters
pub(crate) fn clip_input(args: FfmpegArgs, path: &Path, clip: Option<(f64, f64)>) -> Result<FfmpegArgs> {
    let args = match clip {
        Some((start, _)) => args.args([
            "-fflags",
            "+ignidx",
            "-seek_timestamp",
            "1",
            "-ss",
            &format!("{start:.3}"),
        ]),
        None => args,
    };
    Ok(args.input(try_path_str(path)?))
}

/// Returns the FFmpeg audio codec to use for a container: `copy` whenever it accepts the source.
///
/// # Arguments
///
/// * `source` - The file holding the sound.
/// * `output_extension` - Extension of the output file.
/// * `codec` - Codec of the source, guessed from its extension when unknown.
fn audio_codec_for_mux(source: &Path, output_extension: &str, codec: Option<&str>) -> &'static str {
    let extension = source.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let is_aac = codec.map_or_else(
        || matches!(extension.as_str(), "m4a" | "aac" | "mp4"),
        |c| c.contains("aac") || c.contains("mp4a"),
    );
    let is_webm_audio = codec.map_or_else(
        || matches!(extension.as_str(), "webm" | "opus" | "ogg"),
        |c| c.contains("opus") || c.contains("vorbis"),
    );

    match output_extension.to_lowercase().as_str() {
        // Matroska supports any codec
        "mkv" | "mka" => "copy",
        "webm" if is_webm_audio => "copy",
        "webm" => "libopus",
        "mp4" | "m4a" | "m4v" | "mov" if is_aac => "copy",
        _ => "aac",
    }
}

/// Thread-safe tracker that aggregates concurrent video and audio download streams
/// into a single monotonic progress value from 0.0 to 1.0 based on real transferred bytes.
#[doc(hidden)]
pub struct DualProgressTracker {
    video_downloaded: AtomicU64,
    video_total: AtomicU64,
    audio_downloaded: AtomicU64,
    audio_total: AtomicU64,
    last_emitted: std::sync::Mutex<f64>,
    callback: Box<dyn Fn(f64) + Send + Sync>,
}

impl DualProgressTracker {
    pub fn new(callback: Box<dyn Fn(f64) + Send + Sync>) -> Self {
        Self {
            video_downloaded: AtomicU64::new(0),
            video_total: AtomicU64::new(0),
            audio_downloaded: AtomicU64::new(0),
            audio_total: AtomicU64::new(0),
            last_emitted: std::sync::Mutex::new(0.0),
            callback,
        }
    }

    pub fn on_video_progress(&self, downloaded: u64, total: u64) {
        self.video_downloaded.store(downloaded, Ordering::Release);
        if total > 0 {
            self.video_total.store(total, Ordering::Release);
        }
        self.emit();
    }

    pub fn on_audio_progress(&self, downloaded: u64, total: u64) {
        self.audio_downloaded.store(downloaded, Ordering::Release);
        if total > 0 {
            self.audio_total.store(total, Ordering::Release);
        }
        self.emit();
    }

    fn emit(&self) {
        let v_dl = self.video_downloaded.load(Ordering::Acquire);
        let a_dl = self.audio_downloaded.load(Ordering::Acquire);
        let v_tot = self.video_total.load(Ordering::Acquire);
        let a_tot = self.audio_total.load(Ordering::Acquire);

        let total = v_tot + a_tot;
        if total > 0 {
            let progress = (v_dl + a_dl) as f64 / total as f64;
            let clamped = progress.clamp(0.0, 1.0);
            if let Ok(mut last) = self.last_emitted.lock()
                && clamped >= *last
            {
                *last = clamped;
                (self.callback)(clamped);
            }
        }
    }

    pub fn finish(&self) {
        if let Ok(mut last) = self.last_emitted.lock() {
            *last = 1.0;
            (self.callback)(1.0);
        }
    }
}

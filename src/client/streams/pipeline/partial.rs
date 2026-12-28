use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncWriteExt;

use super::mux::{MuxRequest, clip_input, select_streams};
use super::transfer::TransferOptions;
use crate::download::HttpRangeFetcher;
use crate::download::engine::partial::PartialRange;
use crate::download::manager::EnqueueOptions;
use crate::error::{Error, Result};
use crate::executor::{FfmpegArgs, run_ffmpeg, run_ffmpeg_with_tempfile};
use crate::model::Video;
use crate::model::format::{Extension, Format};
use crate::model::selector::{AudioCodecPreference, AudioQuality, VideoCodecPreference, VideoQuality};
use crate::utils::fs::{TempFileGuard, create_temp_path, try_extension};
use crate::utils::try_path_str;
use crate::{DownloadPriority, Downloader, utils};

/// Initial probe size for container index parsing (512 KB).
const PROBE_SIZE: u64 = 512 * 1024;
/// A server silent for this long ends the download of an HLS clip.
const HLS_STALL_TIMEOUT_MICROS: &str = "30000000";
/// Limit of the download of an HLS clip, whose length depends on the clip.
const HLS_CLIP_TIMEOUT: Duration = Duration::from_secs(24 * 3600);

/// Resolves a partial range to `(start, end)` in seconds.
///
/// # Errors
///
/// Returns an error if the range refers to chapters that the video does not have.
pub(crate) fn resolve_clip(video: &Video, range: &PartialRange) -> Result<(f64, f64)> {
    let missing = |field: &str| Error::VideoMissingField {
        video_id: video.id.clone(),
        field: field.to_string(),
    };
    if range.needs_chapter_metadata() && video.chapters.is_empty() {
        return Err(missing("chapters"));
    }

    range
        .to_time_range(&video.chapters)
        .ok_or_else(|| missing("chapter at requested index"))?
        .get_times()
        .ok_or_else(|| Error::invalid_partial_range("could not resolve time boundaries from partial range"))
}

impl Downloader {
    /// Downloads a specific time window of a video.
    ///
    /// Selects the best video and audio formats, fetches only the bytes around `range` when their
    /// container allows it (the whole streams otherwise), then combines and cuts them with FFmpeg.
    ///
    /// # Arguments
    ///
    /// * `video` - The `Video` metadata struct.
    /// * `range` - The partial range (time or chapters) to download.
    /// * `output` - The output filename/path relative to the download directory.
    ///
    /// # Errors
    ///
    /// Returns an error when the range is invalid, a download fails, or FFmpeg fails.
    ///
    /// # Returns
    ///
    /// The path to the downloaded partial video file.
    pub async fn download_video_partial(
        &self,
        video: &Video,
        range: &PartialRange,
        output: impl AsRef<str>,
    ) -> Result<PathBuf> {
        let clip = resolve_clip(video, range)?;
        let output_path = self.output_dir.join(output.as_ref());
        let (video_format, audio_format) = select_streams(
            video,
            &output_path,
            (VideoQuality::Best, VideoCodecPreference::Any),
            (AudioQuality::Best, AudioCodecPreference::Any),
        )?;

        tracing::info!(video_id = %video.id, start = clip.0, end = clip.1, "✂️ Downloading part of a video");

        let request = MuxRequest {
            video: Some(video),
            video_format,
            audio_format,
            clip: Some(clip),
            priority: DownloadPriority::Normal,
            on_progress: None,
        };
        self.download_and_mux(request, &output_path).await?;
        Ok(output_path)
    }

    /// Downloads only the bytes of `format` that cover `clip`, preceded by its initialization data.
    ///
    /// The file written keeps the timestamps of the whole stream, and starts at the keyframe before
    /// the clip: it must still be cut by FFmpeg.
    ///
    /// # Errors
    ///
    /// Returns an error if the container cannot be read in parts, or if a transfer fails.
    pub(crate) async fn fetch_clip(
        &self,
        format: &Format,
        path: &Path,
        (start, end): (f64, f64),
        options: TransferOptions,
    ) -> Result<()> {
        if format.protocol.is_hls() {
            wait_until(options.available_at.max(format.available_at)).await;
            return self.fetch_hls_clip(format, path, (start, end)).await;
        }
        // shortcut: other containers lose their timestamps when cut, download them whole
        if format.protocol.is_segmented() {
            return Err(Error::invalid_partial_range("stream made of many files"));
        }
        let is_mp4 = matches!(format.download_info.ext, Extension::Mp4 | Extension::M4A);
        if !is_mp4 && format.download_info.ext != Extension::Webm {
            return Err(Error::invalid_partial_range("container without timestamps"));
        }

        let url = format.url()?;
        let headers = format.request_headers();
        let available_at = options.available_at.max(format.available_at);
        wait_until(available_at).await;

        let fetcher = HttpRangeFetcher::new(
            Arc::clone(self.download_manager.client()),
            url.as_str(),
            headers.to_header_map(),
        );
        let (probe, total) = fetcher.fetch_with_total(0, PROBE_SIZE - 1).await?;
        let total = total.ok_or_else(|| Error::invalid_partial_range("size of the file unknown"))?;
        let index = media_seek::parse(&probe, Some(total), &fetcher).await?;
        let range = index
            .find_byte_range(start, end)
            .ok_or_else(|| Error::invalid_partial_range("container index is empty"))?;

        let (init, _) = fetcher.fetch_with_total(0, index.init_end_byte).await?;
        // The offsets of an unfragmented MP4 are only valid in the whole file
        if is_mp4 && !init.windows(4).any(|name| name == b"sidx") {
            return Err(Error::invalid_partial_range("MP4 file is not fragmented"));
        }

        let content = TempFileGuard::new(create_temp_path(path, "clip"));
        let request = EnqueueOptions {
            priority: options.priority,
            progress_callback: options.on_progress,
            http_headers: Some(headers),
            range_constraint: Some((range.start, range.end.min(total.saturating_sub(1)))),
            available_at,
        };
        self.transfer(url, content.path(), request).await?;

        append_to_init(&init, content.path(), path)
            .await
            .map_err(|e| Error::io_with_path("writing partial stream", path, e))
    }

    /// Downloads the segments of an HLS stream around the given window, with their timestamps.
    ///
    /// The file is a Matroska one whatever its extension: it takes any codec and keeps the timestamps.
    async fn fetch_hls_clip(&self, format: &Format, path: &Path, (start, end): (f64, f64)) -> Result<()> {
        let args = FfmpegArgs::new()
            .args(self.ffmpeg_input_args(&format.download_info.http_headers, &format.cookies()))
            .args(["-rw_timeout", HLS_STALL_TIMEOUT_MICROS])
            .args(["-copyts", "-start_at_zero"])
            .args(["-ss", &format!("{start:.3}"), "-t", &format!("{:.3}", end - start)])
            .input(format.url()?)
            .args(["-map", "0:v:0?", "-map", "0:a:0?", "-c", "copy", "-f", "matroska"])
            .overwrite()
            .output(try_path_str(path)?)
            .build();
        let output = run_ffmpeg(&self.libraries.ffmpeg, args, HLS_CLIP_TIMEOUT).await?;
        // FFmpeg skips the segments it cannot read, and still succeeds
        let mut errors = output.stderr.lines();
        match errors.find(|line| line.contains("Failed to open segment")) {
            Some(_) => Err(Error::invalid_partial_range("a segment could not be read")),
            None => Ok(()),
        }
    }

    /// Extracts the `clip` window of a local media file without re-encoding it.
    ///
    /// # Errors
    ///
    /// Returns an error if FFmpeg fails or a path is not valid UTF-8.
    pub(crate) async fn extract_time_range(&self, source: &Path, output: &Path, clip: (f64, f64)) -> Result<()> {
        let args = clip_input(FfmpegArgs::new(), source, Some(clip))?
            .args(["-map", "0:v?", "-map", "0:a?", "-map", "0:s?"])
            .args(["-t", &format!("{:.3}", clip.1 - clip.0), "-map_chapters", "-1"])
            .codec_copy();
        let extension = try_extension(output)?;
        run_ffmpeg_with_tempfile(&self.libraries.ffmpeg, output, &extension, args, self.timeout).await
    }
}

/// Writes `init` followed by the content of the `content` file to `path`.
async fn append_to_init(init: &[u8], content: &Path, path: &Path) -> std::io::Result<()> {
    let mut output = tokio::fs::File::create(path).await?;
    output.write_all(init).await?;
    let mut content = tokio::fs::File::open(content).await?;
    tokio::io::copy(&mut content, &mut output).await?;
    output.flush().await
}

/// Waits until a Unix timestamp, if it is in the future.
pub(crate) async fn wait_until(timestamp: Option<i64>) {
    let remaining = timestamp.map_or(0, |timestamp| timestamp - utils::current_timestamp());
    if let Ok(seconds @ 1..) = u64::try_from(remaining) {
        tracing::info!(seconds, "⏳ Waiting before download as required by the site");
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }
}

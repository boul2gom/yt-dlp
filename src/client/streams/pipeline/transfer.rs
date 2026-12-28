//! Transfer of remote files to disk, through the download manager.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncWriteExt;

use crate::Downloader;
#[cfg(cache)]
use crate::cache::DownloadCache;
use crate::client::streams::pipeline::partial::wait_until;
use crate::download::manager::{DownloadManager, EnqueueOptions};
use crate::download::types::ProgressCallback;
use crate::download::{DownloadPriority, DownloadStatus};
use crate::error::{Error, Result};
use crate::executor::{FfmpegArgs, execute_command_with_lines, run_ffmpeg_with_tempfile};
use crate::model::format::{Extension, Format, HttpHeaders};
#[cfg(cache)]
use crate::utils;
use crate::utils::fs::segments_folder;
use crate::utils::try_path_str;
use crate::utils::validation::sanitize_filename;

/// A server silent for this long, in seconds, makes yt-dlp try the segment again.
const SEGMENTS_STALL_SECS: &str = "30";
/// Limit of the download of a whole HLS or DASH stream, whose length depends on the video.
const SEGMENTS_TIMEOUT: Duration = Duration::from_secs(24 * 3600);
/// What yt-dlp prints while it downloads, as read by [`parse_progress`].
const PROGRESS_TEMPLATE: &str =
    "download:progress %(progress.downloaded_bytes)s %(progress.total_bytes,progress.total_bytes_estimate)s";

/// Options of a transfer, on top of the format to download.
#[derive(Clone, Default)]
pub(crate) struct TransferOptions {
    pub(crate) priority: DownloadPriority,
    pub(crate) on_progress: Option<ProgressCallback>,
    /// Time before which the site refuses the download, in addition to the format's own.
    pub(crate) available_at: Option<i64>,
    /// The page of the video, to ask for new URLs if the server refuses the ones we have.
    pub(crate) page_url: Option<String>,
    /// The file is deleted once processed: only a cache that keeps a copy can use it.
    #[cfg(cache)]
    pub(crate) is_temporary: bool,
}

/// Cancels a download when the future waiting for it is dropped.
struct CancelOnDrop {
    manager: Arc<DownloadManager>,
    id: u64,
    is_finished: bool,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.is_finished {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let manager = Arc::clone(&self.manager);
        let id = self.id;
        runtime.spawn(async move { manager.cancel(id).await });
    }
}

impl Downloader {
    /// Downloads a URL to `path`. Dropping the future cancels the download.
    ///
    /// # Arguments
    ///
    /// * `url` - The URL to download.
    /// * `path` - Where to write it.
    /// * `options` - Queue options, headers and byte range.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnexpectedStatus`] if the server refuses the download,
    /// [`Error::DownloadCancelled`] if it was canceled, [`Error::DownloadFailed`] otherwise.
    pub(crate) async fn transfer(&self, url: &str, path: &Path, options: EnqueueOptions) -> Result<()> {
        let manager = Arc::clone(&self.download_manager);
        let id = manager
            .enqueue_internal(url.to_string(), path.to_path_buf(), options)
            .await;
        let mut guard = CancelOnDrop {
            manager,
            id,
            is_finished: false,
        };
        let status = guard.manager.wait_for_completion(id).await;
        guard.is_finished = true;

        match status {
            Some(DownloadStatus::Completed) => Ok(()),
            Some(DownloadStatus::Canceled) => Err(Error::DownloadCancelled { download_id: id }),
            Some(DownloadStatus::Failed {
                http_status: Some(status),
                ..
            }) => Err(Error::UnexpectedStatus {
                status,
                url: url.to_string(),
            }),
            Some(DownloadStatus::Failed { reason, .. }) => Err(Error::download_failed(id, reason)),
            _ => Err(Error::download_failed(id, "unexpected download status")),
        }
    }

    /// Downloads an HLS or DASH stream, made of many small files, into a single one.
    ///
    /// yt-dlp downloads the files, several at a time, in a folder next to `path`. An interrupted download
    /// leaves the folder there, and the next one to the same `path` resumes it.
    // shortcut: these downloads do not go through the download manager, which neither limits nor announces
    // them; give them a task there if its events are needed
    async fn fetch_segments(
        &self,
        format: &Format,
        path: &Path,
        on_progress: Option<ProgressCallback>,
        url: &str,
    ) -> Result<()> {
        let folder = segments_folder(path);
        tokio::fs::create_dir_all(&folder)
            .await
            .map_err(|e| Error::io_with_path("creating the folder of the segments", &folder, e))?;

        let extension = match format.download_info.ext {
            Extension::None | Extension::Unknown => "mkv",
            extension => extension.as_str(),
        };
        // Another video or quality downloaded to the same path must not be resumed with these segments
        let name = format!("{}-{}", format.video_id.as_deref().unwrap_or("video"), format.format_id);
        let stream = folder.join(format!("{}.{extension}", sanitize_filename(&name)));
        let info = folder.join("info.json");
        write_private(&info, &segments_info(format, extension)?)
            .await
            .map_err(|e| Error::io_with_path("writing the description of the stream", &info, e))?;

        let args = self.segments_args(&info, &stream)?;
        let on_line = |line: &str| {
            if let (Some(callback), Some((downloaded, total))) = (&on_progress, parse_progress(line)) {
                callback(downloaded, total);
            }
        };
        let result = execute_command_with_lines(&self.libraries.youtube, &args, SEGMENTS_TIMEOUT, on_line).await;
        let _ = tokio::fs::remove_file(&info).await;
        result.map_err(|error| refused_status(error, url))?;

        // The segments put end to end are not always a valid file of their type
        let args = FfmpegArgs::new()
            .input(try_path_str(&stream)?)
            .args(["-map", "0:v:0?", "-map", "0:a:0?", "-c", "copy"]);
        run_ffmpeg_with_tempfile(&self.libraries.ffmpeg, path, extension, args, SEGMENTS_TIMEOUT).await?;
        if let Err(e) = tokio::fs::remove_dir_all(&folder).await {
            tracing::warn!(folder = ?folder, error = %e, "Failed to delete the segments");
        }
        Ok(())
    }

    /// Returns the yt-dlp options that download the stream described by `info` to `stream`.
    fn segments_args(&self, info: &Path, stream: &Path) -> Result<Vec<String>> {
        let retries = self.download_manager.retry_attempts().to_string();
        let parallel = self.download_manager.parallel_segments().max(1).to_string();
        // yt-dlp reads the output path as a template
        let output = try_path_str(stream)?.replace('%', "%%");
        let args = [
            "--ignore-config",
            "--load-info-json",
            try_path_str(info)?,
            "--format",
            "best*",
            "--output",
            &output,
            "--ffmpeg-location",
            try_path_str(&self.libraries.ffmpeg)?,
            "--concurrent-fragments",
            &parallel,
            "--retries",
            &retries,
            "--fragment-retries",
            &retries,
            "--abort-on-unavailable-fragments",
            "--socket-timeout",
            SEGMENTS_STALL_SECS,
            "--downloader",
            "m3u8:native",
            "--fixup",
            "never",
            "--newline",
            "--progress-template",
            PROGRESS_TEMPLATE,
        ];
        let mut args: Vec<String> = args.map(str::to_string).into();
        if let Some(proxy) = &self.proxy {
            args.extend(["--proxy".to_string(), proxy.to_ytdlp_arg()]);
        }
        Ok(args)
    }

    /// Returns the FFmpeg options that reach a URL like the HTTP client does.
    ///
    /// The cookies have their own option: FFmpeg only sends them to the servers they are meant for.
    pub(crate) fn ffmpeg_input_args(&self, http_headers: &HttpHeaders, cookies: &[String]) -> Vec<String> {
        let headers: String = http_headers
            .to_header_map()
            .iter()
            .filter_map(|(name, value)| Some(format!("{name}: {}\r\n", value.to_str().ok()?)))
            .collect();

        let mut args = Vec::new();
        if !headers.is_empty() {
            args.extend(["-headers".to_string(), headers]);
        }
        if !cookies.is_empty() {
            args.extend(["-cookies".to_string(), cookies.join("\n")]);
        }
        if let Some(proxy) = &self.proxy {
            args.extend(["-http_proxy".to_string(), proxy.to_ytdlp_arg()]);
        }
        args
    }

    /// Copies a format from the cache to `path`, or downloads it and caches it.
    ///
    /// # Arguments
    ///
    /// * `format` - The format to download.
    /// * `path` - Where to write it.
    /// * `options` - Priority, progress callback and availability.
    ///
    /// # Errors
    ///
    /// Returns an error if the format has no URL or the transfer fails.
    pub(crate) async fn fetch_format(&self, format: &Format, path: &Path, options: TransferOptions) -> Result<()> {
        #[cfg(cache)]
        if let Some(cache) = &self.cache
            && let Some(video_id) = &format.video_id
            && let Ok(Some((_, cached_path))) = cache
                .downloads
                .get_by_video_and_format(video_id, &format.format_id)
                .await
        {
            tracing::debug!(format_id = format.format_id, "🔍 Using cached format");
            return utils::fs::copy_file(&cached_path, path).await;
        }

        let page_url = options.page_url.clone();
        let result = self.fetch_url(format, path, options.clone()).await;
        match self.refreshed_format(&result, format, page_url).await {
            Some(fresh) => self.fetch_url(&fresh, path, options.clone()).await?,
            None => result?,
        }

        #[cfg(cache)]
        if let Some(cache) = &self.cache
            && (cfg!(persistent_cache) || !options.is_temporary)
        {
            cache_format(&cache.downloads, format, path).await;
        }
        Ok(())
    }

    /// Asks the site for the format again if its URL was refused.
    ///
    /// The URLs expire, and those of a whole YouTube answer are sometimes refused from the start.
    pub(crate) async fn refreshed_format<T>(
        &self,
        result: &Result<T>,
        format: &Format,
        page_url: Option<String>,
    ) -> Option<Format> {
        let error = result.as_ref().err()?;
        if !matches!(error.http_status(), Some(403 | 410)) {
            return None;
        }
        let page_url = match (page_url, &format.video_id) {
            (Some(url), _) => url,
            (None, Some(id)) => self.get_video_by_id(id).await?.webpage_url?,
            (None, None) => return None,
        };

        tracing::warn!(format_id = format.format_id, error = %error, "URL refused, asking for a new one");
        let video = self.fetch_video_infos_fresh(page_url).await.ok()?;
        video.formats.into_iter().find(|f| f.format_id == format.format_id)
    }

    /// Downloads a format from the URL it holds.
    async fn fetch_url(&self, format: &Format, path: &Path, options: TransferOptions) -> Result<()> {
        if format.protocol.is_segmented() {
            wait_until(options.available_at.max(format.available_at)).await;
            self.fetch_segments(format, path, options.on_progress, format.url()?)
                .await
        } else {
            let request = EnqueueOptions {
                priority: options.priority,
                progress_callback: options.on_progress,
                http_headers: Some(format.request_headers()),
                range_constraint: None,
                available_at: options.available_at.max(format.available_at),
            };
            self.transfer(format.url()?, path, request).await
        }
    }
}

/// Writes a file that only the current user can read: it holds the cookies and signed URLs of the format.
async fn write_private(path: &Path, content: &[u8]) -> std::io::Result<()> {
    // The permissions only apply to a new file
    let _ = tokio::fs::remove_file(path).await;
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path).await?;
    file.write_all(content).await?;
    file.flush().await
}

/// Describes a format to yt-dlp, the way its own `--dump-json` does.
fn segments_info(format: &Format, extension: &str) -> Result<Vec<u8>> {
    let mut format = serde_json::to_value(format)?;
    remove_empty(&mut format);
    format["ext"] = extension.into();
    let info = serde_json::json!({
        "id": "stream", "title": "stream", "extractor": "stream", "extractor_key": "Generic", "formats": [format],
    });
    Ok(serde_json::to_vec(&info)?)
}

/// Removes what the site did not give: yt-dlp would send the empty headers.
fn remove_empty(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.retain(|_, field| !field.is_null() && field.as_str() != Some(""));
            fields.values_mut().for_each(remove_empty);
        }
        Value::Array(items) => items.iter_mut().for_each(remove_empty),
        _ => {}
    }
}

/// Reads the downloaded and total bytes from a line printed with [`PROGRESS_TEMPLATE`].
fn parse_progress(line: &str) -> Option<(u64, u64)> {
    let (downloaded, total) = line.strip_prefix("progress ")?.split_once(' ')?;
    // The estimated total is a decimal number
    Some((downloaded.parse().ok()?, total.parse::<f64>().ok()? as u64))
}

/// Turns the error of yt-dlp into the HTTP status it mentions, if any.
fn refused_status(error: Error, url: &str) -> Error {
    let status = match &error {
        Error::CommandFailed { stderr, .. } => stderr
            .split_once("HTTP Error ")
            .and_then(|(_, rest)| rest.get(..3)?.parse().ok()),
        _ => None,
    };
    match status {
        Some(status) => Error::UnexpectedStatus {
            status,
            url: url.to_string(),
        },
        None => error,
    }
}

/// Caches a downloaded format. A failure is only logged: the download itself succeeded.
#[cfg(cache)]
async fn cache_format(downloads: &DownloadCache, format: &Format, path: &Path) {
    let name = utils::try_name(path).unwrap_or_default();
    let result = downloads
        .put_file(path, name, format.video_id.clone(), Some(format))
        .await;
    if let Err(e) = result {
        tracing::warn!(error = %e, "Failed to cache format");
    }
}

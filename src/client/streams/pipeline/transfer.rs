//! Transfer of remote files to disk, through the download manager.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::Downloader;
#[cfg(cache)]
use crate::cache::DownloadCache;
use crate::download::manager::{DownloadManager, EnqueueOptions};
use crate::download::types::ProgressCallback;
use crate::download::{DownloadPriority, DownloadStatus};
use crate::error::{Error, Result};
use crate::executor::{FfmpegArgs, run_ffmpeg};
use crate::model::format::{Extension, Format, HttpHeaders};
#[cfg(cache)]
use crate::utils;
use crate::utils::fs::{TempFileGuard, create_temp_path};
use crate::utils::try_path_str;

/// A server silent for this long ends an HLS download.
const HLS_STALL_TIMEOUT_MICROS: &str = "30000000";
/// Limit of a whole HLS download, whose length depends on the video.
const HLS_TIMEOUT: Duration = Duration::from_secs(24 * 3600);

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

    /// Downloads an HLS stream, made of many small files, into a single one.
    // shortcut: FFmpeg reads one segment after the other, without progress nor resuming; use the segment
    // downloads of the live engine if long HLS videos are too slow
    async fn fetch_hls(&self, format: &Format, path: &Path) -> Result<()> {
        let extension = match format.download_info.ext {
            Extension::None | Extension::Unknown => "mkv",
            extension => extension.as_str(),
        };
        crate::utils::create_parent_dir(path).await?;
        let mut file = TempFileGuard::new(create_temp_path(path, extension));

        let args = FfmpegArgs::new()
            .args(self.ffmpeg_input_args(&format.download_info.http_headers))
            .args(["-rw_timeout", HLS_STALL_TIMEOUT_MICROS])
            .input(format.url()?)
            .args(["-map", "0:v:0?", "-map", "0:a:0?", "-c", "copy"])
            .overwrite()
            .output(try_path_str(file.path())?)
            .build();
        let output = run_ffmpeg(&self.libraries.ffmpeg, args, HLS_TIMEOUT).await?;
        // FFmpeg skips the segments it cannot read, and still succeeds
        if let Some(error) = output
            .stderr
            .lines()
            .find(|line| line.contains("Failed to open segment"))
        {
            return Err(Error::FormatIncompatible {
                format_id: format.format_id.clone(),
                reason: format!("incomplete HLS stream: {error}"),
            });
        }

        tokio::fs::rename(file.path(), path)
            .await
            .map_err(|e| Error::io_with_path("moving HLS download", path, e))?;
        file.disarm();
        Ok(())
    }

    /// Returns the FFmpeg options that reach a URL like the HTTP client does.
    pub(crate) fn ffmpeg_input_args(&self, http_headers: &HttpHeaders) -> Vec<String> {
        let headers: String = http_headers
            .to_header_map()
            .iter()
            .filter_map(|(name, value)| Some(format!("{name}: {}\r\n", value.to_str().ok()?)))
            .collect();

        let mut args = Vec::new();
        if !headers.is_empty() {
            args.extend(["-headers".to_string(), headers]);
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
        if format.protocol.is_hls() {
            self.fetch_hls(format, path).await
        } else {
            let request = EnqueueOptions {
                priority: options.priority,
                progress_callback: options.on_progress,
                http_headers: Some(format.download_info.http_headers.clone()),
                range_constraint: None,
                available_at: options.available_at.max(format.available_at),
            };
            self.transfer(format.url()?, path, request).await
        }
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

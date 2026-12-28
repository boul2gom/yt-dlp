//! Transfer of remote files to disk, through the download manager.

use std::path::Path;
use std::sync::Arc;

use crate::Downloader;
#[cfg(cache)]
use crate::cache::DownloadCache;
use crate::download::manager::{DownloadManager, EnqueueOptions};
use crate::download::types::ProgressCallback;
use crate::download::{DownloadPriority, DownloadStatus};
use crate::error::{Error, Result};
use crate::model::format::Format;
#[cfg(cache)]
use crate::utils;

/// Options of a transfer, on top of the format to download.
#[derive(Clone, Default)]
pub(crate) struct TransferOptions {
    pub(crate) priority: DownloadPriority,
    pub(crate) on_progress: Option<ProgressCallback>,
    /// Time before which the site refuses the download, in addition to the format's own.
    pub(crate) available_at: Option<i64>,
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

        let request = EnqueueOptions {
            priority: options.priority,
            progress_callback: options.on_progress,
            http_headers: Some(format.download_info.http_headers.clone()),
            range_constraint: None,
            available_at: options.available_at.max(format.available_at),
        };
        self.transfer(format.url()?, path, request).await?;

        #[cfg(cache)]
        if let Some(cache) = &self.cache
            && (cfg!(persistent_cache) || !options.is_temporary)
        {
            cache_format(&cache.downloads, format, path).await;
        }
        Ok(())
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

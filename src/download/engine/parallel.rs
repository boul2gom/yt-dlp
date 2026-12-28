//! Parallel segment download machinery for the HTTP fetcher.
//!
//! Contains the parallel download pipeline, segment management, progress tracking,
//! and simple download fallback. These are `impl Fetcher` methods split from
//! `fetcher.rs` for file-size constraints.

use std::cmp::min;
#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use futures_util::{StreamExt, stream};
use reqwest::header::{CONTENT_RANGE, RANGE};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

use super::fetcher::Fetcher;
use crate::download::engine::segment::SegmentContext;
use crate::error::{Error, Result};
use crate::utils::fs;
use crate::utils::retry::is_http_error_retryable;

// Batch write threshold: flush to disk when buffered data reaches this size
const WRITE_BATCH_SIZE: usize = 256 * 1024;

/// Writes `batch` to `file` at the given `offset` using positional I/O inside `spawn_blocking`.
///
/// Uses `write_all_at` on Unix and a `seek_write` loop on Windows so that multiple segments
/// can write concurrently without holding a lock on the file handle.
///
/// # Arguments
///
/// * `file` - Shared file handle opened for writing.
/// * `batch` - Byte buffer to write.
/// * `offset` - File-local byte offset at which to begin writing.
///
/// # Errors
///
/// Returns an I/O error if the write fails or `seek_write` returns zero.
async fn write_batch_to_file(file: Arc<std::fs::File>, batch: Vec<u8>, offset: u64) -> Result<()> {
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        #[cfg(unix)]
        file.write_all_at(&batch, offset)?;
        #[cfg(windows)]
        {
            let mut written = 0usize;
            while written < batch.len() {
                let n = file.seek_write(&batch[written..], offset + written as u64)?;
                if n == 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "seek_write returned 0",
                    ));
                }
                written += n;
            }
        }
        Ok(())
    })
    .await?
    .map_err(Into::into)
}

/// Error for a segment whose body does not match the requested range.
fn segment_length_error(received: u64, expected: u64) -> Error {
    let reason = format!("segment has {received} bytes instead of {expected}");
    Error::io(
        "download segment",
        std::io::Error::new(std::io::ErrorKind::UnexpectedEof, reason),
    )
}

/// Returns `true` if downloading the same segment again may succeed.
fn is_segment_error_retryable(error: &Error) -> bool {
    match error {
        Error::Http { source, .. } => is_http_error_retryable(source),
        Error::IO { source, .. } => source.kind() == std::io::ErrorKind::UnexpectedEof,
        _ => false,
    }
}

/// Sends `request`, streams the response body into `context.file`, and tracks byte counts.
///
/// Writes are batched in [`WRITE_BATCH_SIZE`] chunks to minimise `spawn_blocking` calls.
/// `attempt_bytes` is incremented for every byte received; the caller should subtract it
/// from `context.downloaded_bytes` on error to avoid double-counting on retry.
async fn stream_response_chunks(
    request: reqwest::RequestBuilder,
    context: &SegmentContext,
    start: u64,
    expected_bytes: u64,
    attempt_bytes: &mut u64,
) -> Result<()> {
    let response = request.send().await?.error_for_status()?;
    // A server that ignores the range sends the whole file, which must not land at this offset
    if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return Err(Error::UnexpectedStatus {
            status: response.status().as_u16(),
            url: response.url().to_string(),
        });
    }

    let mut current_offset = start - context.file_offset_base;
    let mut chunk_stream = response.bytes_stream();
    let mut write_buf: Vec<u8> = Vec::with_capacity(WRITE_BATCH_SIZE);
    let mut buf_offset = current_offset;

    while let Some(chunk_result) = chunk_stream.next().await {
        let chunk = chunk_result?;
        let chunk_len = chunk.len() as u64;
        if *attempt_bytes + chunk_len > expected_bytes {
            return Err(segment_length_error(*attempt_bytes + chunk_len, expected_bytes));
        }
        write_buf.extend_from_slice(&chunk);
        current_offset += chunk_len;

        if write_buf.len() >= WRITE_BATCH_SIZE {
            let batch = std::mem::replace(&mut write_buf, Vec::with_capacity(WRITE_BATCH_SIZE));
            write_batch_to_file(Arc::clone(&context.file), batch, buf_offset).await?;
            buf_offset = current_offset;
        }

        *attempt_bytes += chunk_len;
        let new_total = context.downloaded_bytes.fetch_add(chunk_len, Ordering::Relaxed) + chunk_len;
        if let Some(callback) = &context.progress_callback {
            callback(new_total, context.total_bytes);
        }
    }

    if !write_buf.is_empty() {
        write_batch_to_file(Arc::clone(&context.file), write_buf, buf_offset).await?;
    }

    if *attempt_bytes != expected_bytes {
        return Err(segment_length_error(*attempt_bytes, expected_bytes));
    }

    Ok(())
}

impl Fetcher {
    /// Runs the shared parallel segment download pipeline.
    ///
    /// Handles `.parts` progress tracking, resume detection, segment filtering,
    /// concurrent downloading, progress callback, and cleanup. Both [`fetch_asset`]
    /// and [`fetch_asset_range`] delegate to this method after computing their
    /// respective byte ranges.
    ///
    /// The `.parts` file exists for as long as the destination is incomplete, including after a
    /// failure or a cancellation.
    ///
    /// # Arguments
    ///
    /// * `ranges` - Byte ranges to download (URL-absolute, inclusive `[start, end]` pairs).
    /// * `file_offset_base` - Subtracted from each range's start to get the file-local write offset.
    /// * `total_bytes` - Total byte count expected for the download (used for progress callbacks).
    /// * `destination` - Destination path (used to derive the `.parts` tracking file path).
    ///
    /// # Errors
    ///
    /// Returns an error if any segment fails after all retry attempts.
    pub(super) async fn run_parallel_segments(
        &self,
        ranges: Vec<(u64, u64)>,
        file_offset_base: u64,
        total_bytes: u64,
        destination: &Path,
    ) -> Result<()> {
        let parts_path = PathBuf::from(format!("{}.parts", destination.display()));
        let file_size = tokio::fs::metadata(destination).await.ok().map(|m| m.len());
        if file_size == Some(total_bytes) && !parts_path.exists() {
            tracing::debug!(
                destination = ?destination,
                size = total_bytes,
                "✅ File already exists with correct size, skipping download"
            );
            return Ok(());
        }

        let layout = format!("{} {} {}", total_bytes, self.segment_size, file_offset_base);
        // A partial file always has its final size: with another size, something else replaced it
        let resumed_segments = match file_size {
            Some(size) if size == total_bytes => Self::load_segment_progress(&parts_path, &layout, ranges.len()).await,
            _ => None,
        };
        if resumed_segments.is_none() {
            // Written before the destination is touched, so it can never pass for a complete file
            tokio::fs::write(&parts_path, format!("{layout}\n")).await?;
        }
        let downloaded_segments = resumed_segments.unwrap_or_else(|| vec![false; ranges.len()]);
        let file = Arc::new(self.open_download_file(destination, file_size, total_bytes).await?);

        let parallel_segments = min(self.parallel_segments, ranges.len());

        tracing::debug!(
            parallel_segments,
            segment_size = self.segment_size,
            total_bytes,
            "⚙️ Calculated parallel download segments"
        );

        let ranges_to_download: Vec<(usize, (u64, u64))> = ranges
            .iter()
            .enumerate()
            .filter(|&(i, _)| !downloaded_segments[i])
            .map(|(i, &range)| (i, range))
            .collect();

        tracing::debug!(
            completed = downloaded_segments.iter().filter(|&&x| x).count(),
            total = ranges.len(),
            "🔄 Resuming download"
        );

        // At least 1: a stream buffering nothing never ends, even when no segment is left
        let parallel_count = min(parallel_segments, ranges_to_download.len()).max(1);

        let downloaded_bytes = Arc::new(AtomicU64::new(
            downloaded_segments
                .iter()
                .enumerate()
                .filter(|&(_, &downloaded)| downloaded)
                .map(|(i, _)| {
                    let (start, end) = ranges[i];
                    end - start + 1
                })
                .sum(),
        ));

        let downloaded_segments = Arc::new(Mutex::new(downloaded_segments));

        // After a failure, the segments in progress are finished and kept, but no other is started
        let has_failed = AtomicBool::new(false);
        let has_failed = &has_failed;

        let results = stream::iter(ranges_to_download)
            .map(|(segment_index, (start, end))| {
                let context = SegmentContext {
                    file: Arc::clone(&file),
                    downloaded_bytes: Arc::clone(&downloaded_bytes),
                    progress_callback: self.progress_callback.as_ref().map(Arc::clone),
                    total_bytes,
                    file_offset_base,
                };
                let downloaded_segments = Arc::clone(&downloaded_segments);
                let parts_path = &parts_path;

                async move {
                    if has_failed.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    self.download_and_track_segment(
                        segment_index,
                        start,
                        end,
                        &context,
                        &downloaded_segments,
                        parts_path,
                    )
                    .await
                    .inspect_err(|_| has_failed.store(true, Ordering::Relaxed))
                }
            })
            .buffer_unordered(parallel_count)
            .collect::<Vec<Result<()>>>()
            .await;
        results.into_iter().collect::<Result<()>>()?;

        if let Some(callback) = &self.progress_callback {
            callback(total_bytes, total_bytes);
        }

        // The file is complete: a tracking file left behind only costs a check next time
        fs::remove_temp_file(&parts_path).await;

        Ok(())
    }

    /// Asks the server for the first byte of the file, to learn its size.
    ///
    /// Uses `GET Range: bytes=0-0` instead of HEAD for better CDN compatibility.
    ///
    /// # Returns
    ///
    /// The total size, or `None` if the file cannot be downloaded in segments: the server ignores
    /// ranges, does not tell the size, or the file is empty.
    ///
    /// # Errors
    ///
    /// Returns an error if the server cannot be reached or answers with an error status.
    pub(super) async fn probe_range_support(&self) -> Result<Option<u64>> {
        let headers = self.extra_headers.clone().unwrap_or_default();
        let response = self
            .send_with_retry(|| {
                self.client
                    .get(&self.url)
                    .headers(headers.clone())
                    .header(RANGE, "bytes=0-0")
            })
            .await;
        let response = match response {
            // An empty file has no first byte
            Err(Error::UnexpectedStatus { status: 416, .. }) => return Ok(None),
            response => response?,
        };

        if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            tracing::debug!(url = %self.url, "⚙️ Server does not support range requests");
            return Ok(None);
        }

        // Content-Range: bytes 0-0/<total_size>, where the size is `*` when unknown
        let total = response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.rsplit('/').next())
            .and_then(|s| s.parse::<u64>().ok());
        if total.is_none() {
            tracing::debug!(url = %self.url, "⚙️ Server does not tell the file size");
        }
        Ok(total)
    }

    /// Opens an existing file for resume or creates a new one, pre-allocated to the target size.
    ///
    /// Returns a `std::fs::File` so that parallel segments can perform lock-free positional
    /// writes via `write_all_at` (Unix) / `seek_write` (Windows) without holding a Mutex.
    pub(super) async fn open_download_file(
        &self,
        destination: &Path,
        file_size: Option<u64>,
        content_length: u64,
    ) -> Result<std::fs::File> {
        if let Some(existing_size) = file_size {
            tracing::debug!(
                destination = ?destination,
                existing_size = existing_size,
                total_size = content_length,
                "🔄 Resuming download of existing file"
            );

            let file = tokio::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(destination)
                .await?;

            file.set_len(content_length).await?;
            Ok(file.into_std().await)
        } else {
            tracing::debug!(
                destination = ?destination,
                total_size = content_length,
                "📥 Creating new file for download"
            );

            fs::create_parent_dir(destination).await?;
            let file = fs::create_file(destination).await?;
            file.set_len(content_length).await?;
            Ok(file.into_std().await)
        }
    }

    /// Loads the segments already written, as recorded in the `.parts` tracking file.
    ///
    /// Returns `None` if there is no such file, or if it describes a download split differently.
    async fn load_segment_progress(parts_path: &Path, layout: &str, ranges_count: usize) -> Option<Vec<bool>> {
        let content = tokio::fs::read_to_string(parts_path).await.ok()?;
        let indices = content.strip_prefix(layout)?.strip_prefix('\n')?;

        let mut downloaded = vec![false; ranges_count];
        for index in indices.lines().filter_map(|line| line.parse::<usize>().ok()) {
            if let Some(segment) = downloaded.get_mut(index) {
                *segment = true;
            }
        }
        Some(downloaded)
    }

    /// Downloads a single segment and tracks progress in the .parts file.
    /// Retry logic is handled internally by `download_segment` via `retry_policy`.
    async fn download_and_track_segment(
        &self,
        segment_index: usize,
        start: u64,
        end: u64,
        context: &SegmentContext,
        downloaded_segments: &Mutex<Vec<bool>>,
        parts_path: &Path,
    ) -> Result<()> {
        self.download_segment(&self.url, start, end, context).await?;

        let mut segments = downloaded_segments.lock().await;
        segments[segment_index] = true;

        // Not created again: it may just have been deleted along with an abandoned download
        if let Ok(mut file) = tokio::fs::OpenOptions::new().append(true).open(parts_path).await {
            let _ = file.write_all(format!("{}\n", segment_index).as_bytes()).await;
            let _ = file.flush().await;
        }

        Ok(())
    }

    /// Downloads a specific segment of the file.
    ///
    /// File write position is derived from `start - context.file_offset_base`. For regular
    /// downloads `file_offset_base` is `0`; for range downloads it is the first byte of the
    /// range so the segment is always written from byte 0 in the destination file.
    ///
    /// Writes are performed via positional I/O (`write_all_at` / `seek_write`) inside
    /// `spawn_blocking`, so multiple segments can write concurrently without holding a lock.
    async fn download_segment(&self, url: &str, start: u64, end: u64, context: &SegmentContext) -> Result<()> {
        let client = Arc::clone(&self.client);

        let range_header = format!("bytes={}-{}", start, end);
        let url_clone = url.to_string();
        let range_clone = range_header.clone();

        self.retry_policy
            .execute_with_condition(
                || async {
                    // Track bytes downloaded in this attempt locally to avoid
                    // corrupting the global counter when other segments run concurrently
                    let mut attempt_bytes: u64 = 0;

                    let mut req = client.get(&url_clone).header(RANGE, &range_clone);
                    if let Some(ref headers) = self.extra_headers {
                        for (key, value) in headers.iter() {
                            req = req.header(key, value);
                        }
                    }

                    let result = stream_response_chunks(req, context, start, end - start + 1, &mut attempt_bytes).await;

                    // Rollback only this attempt's bytes on failure to prevent double-counting on retry
                    if result.is_err() && attempt_bytes > 0 {
                        context.downloaded_bytes.fetch_sub(attempt_bytes, Ordering::Relaxed);
                    }

                    result
                },
                is_segment_error_retryable,
            )
            .await?;

        Ok(())
    }

    /// Simple download method without parallel optimizations, started over after a transient failure.
    pub(super) async fn fetch_asset_simple(&self, destination: PathBuf) -> Result<()> {
        // Left by an earlier segmented download, whose segments are about to be overwritten
        fs::remove_temp_file(PathBuf::from(format!("{}.parts", destination.display()))).await;

        self.retry_policy
            .execute_with_condition(|| self.stream_to_file(&destination), is_segment_error_retryable)
            .await
    }

    /// Downloads the whole file in a single request.
    async fn stream_to_file(&self, destination: &Path) -> Result<()> {
        tracing::debug!(
            url = %self.url,
            destination = ?destination,
            "📥 Using simple download (no parallel segments)"
        );

        // Ensure the destination directory exists
        fs::create_parent_dir(destination).await?;

        let headers = self.extra_headers.clone().unwrap_or_default();
        let response = self
            .client
            .get(&self.url)
            .headers(headers)
            .send()
            .await?
            .error_for_status()?;
        let total_bytes = response.content_length().unwrap_or(0);
        let mut dest = fs::create_file(destination).await?;
        let mut stream = response.bytes_stream();
        let mut buffer = Vec::with_capacity(1024 * 1024);
        let mut downloaded_bytes = 0;

        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            buffer.extend_from_slice(&chunk);

            // Update progress
            downloaded_bytes += chunk.len() as u64;

            // Call progress callback if available
            if let Some(callback) = &self.progress_callback {
                callback(downloaded_bytes, total_bytes);
            }

            // Write the buffer when it reaches a certain size
            if buffer.len() >= 1024 * 1024 {
                dest.write_all(&buffer).await?;
                buffer.clear();
            }
        }

        // Write remaining data
        if !buffer.is_empty() {
            dest.write_all(&buffer).await?;
        }

        dest.flush().await?;

        Ok(())
    }
}

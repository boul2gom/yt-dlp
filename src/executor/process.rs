//! Process execution and output handling.

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt};

use crate::error::{Error, Result};

/// Number of stderr characters shown in the log when a command fails.
const STDERR_PREVIEW_CHARS: usize = 100;

/// Receives the lines printed by a command, as they come.
type LineCallback<'a> = Box<dyn FnMut(&str) + Send + 'a>;

/// Represents the output of a process.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessOutput {
    /// The stdout of the process.
    pub stdout: String,
    /// The stderr of the process.
    pub stderr: String,
    /// The exit code of the process.
    pub code: i32,
}

impl std::fmt::Display for ProcessOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ProcessOutput(code={}, stdout_len={}, stderr_len={})",
            self.code,
            self.stdout.len(),
            self.stderr.len()
        )
    }
}

/// Executes a command with the given arguments and timeout.
///
/// # Arguments
///
/// * `executable_path` - Path to the executable
/// * `args` - Arguments to pass to the command
/// * `timeout` - Maximum duration to wait for the process
///
/// # Errors
///
/// Returns an error if the command fails, times out, or cannot be executed
pub async fn execute_command(
    executable_path: impl Into<PathBuf>,
    args: &[String],
    timeout: Duration,
) -> Result<ProcessOutput> {
    execute_command_internal(executable_path, args, timeout, None, None).await
}

/// Executes a command and gives each line it prints to `on_line`, instead of returning them.
///
/// # Errors
///
/// Returns an error if the command fails, times out, or cannot be executed
pub(crate) async fn execute_command_with_lines(
    executable_path: impl Into<PathBuf>,
    args: &[String],
    timeout: Duration,
    on_line: impl FnMut(&str) + Send,
) -> Result<ProcessOutput> {
    execute_command_internal(executable_path, args, timeout, None, Some(Box::new(on_line))).await
}

/// Executes a command and redirects stdout to a file.
///
/// # Arguments
///
/// * `executable_path` - Path to the executable
/// * `args` - Arguments to pass to the command
/// * `timeout` - Maximum duration to wait for the process
/// * `output_path` - Path to the file where stdout will be written
///
/// # Errors
///
/// Returns an error if the command fails, times out, or cannot be executed
pub async fn execute_command_to_file(
    executable_path: impl Into<PathBuf>,
    args: &[String],
    timeout: Duration,
    output_path: impl Into<PathBuf>,
) -> Result<ProcessOutput> {
    execute_command_internal(executable_path, args, timeout, Some(output_path.into()), None).await
}

/// Internal command execution with optional file output
///
/// # Arguments
///
/// * `executable_path` - Path to the executable
/// * `args` - Arguments to pass to the command
/// * `timeout` - Maximum duration to wait for the process
/// * `output_path` - Optional path to redirect stdout to a file
/// * `on_line` - Optional receiver of the lines of stdout, which are then not kept
///
/// # Returns
///
/// ProcessOutput containing stdout (if not redirected), stderr, and exit code
///
/// # Errors
///
/// Returns an error if the command fails, times out, or cannot be executed
// LCOV_EXCL_START — requires real yt-dlp/ffmpeg binary on PATH
async fn execute_command_internal(
    executable_path: impl Into<PathBuf>,
    args: &[String],
    timeout: Duration,
    output_path: Option<PathBuf>,
    on_line: Option<LineCallback<'_>>,
) -> Result<ProcessOutput> {
    let executable_path: PathBuf = executable_path.into();

    tracing::debug!(
        executable = ?executable_path,
        arg_count = args.len(),
        timeout_secs = timeout.as_secs(),
        output_to_file = output_path.is_some(),
        output_path = ?output_path,
        "⚙️ Starting command execution"
    );

    let mut command = tokio::process::Command::new(&executable_path);
    // The caller cannot answer a prompt, and a dropped future must not leave the process running
    command.stdin(std::process::Stdio::null()).kill_on_drop(true);

    // Configure stdout: either pipe (memory) or file
    if let Some(path) = &output_path {
        let file = std::fs::File::create(path)?;
        command.stdout(std::process::Stdio::from(file));
    } else {
        command.stdout(std::process::Stdio::piped());
    }

    command.stderr(std::process::Stdio::piped());

    #[cfg(target_os = "windows")]
    command.creation_flags(0x08000000);

    command.args(args);

    tracing::debug!(
        executable = ?executable_path,
        "⚙️ Spawning child process"
    );

    let mut child = command.spawn()?;

    tracing::debug!(
        executable = ?executable_path,
        pid = ?child.id(),
        "✅ Child process spawned"
    );

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    tracing::debug!(
        executable = ?executable_path,
        timeout_secs = timeout.as_secs(),
        "⚙️ Waiting for process to complete"
    );

    // Read here rather than in tasks: a dropped future closes the pipes, which also ends the
    // children that the process started
    let run = async { tokio::try_join!(child.wait(), read_stream(stdout, on_line), read_stream(stderr, None)) };
    let (exit_status, stdout, stderr) = match tokio::time::timeout(timeout, run).await {
        Ok(result) => result?,
        Err(_) => {
            tracing::warn!(
                executable = ?executable_path,
                timeout_secs = timeout.as_secs(),
                "⚙️ Process timed out, killing it"
            );

            if let Err(e) = child.kill().await {
                tracing::error!(
                    executable = ?executable_path,
                    error = %e,
                    "⚙️ Failed to kill process after timeout"
                );
            } else if let Err(e) = child.wait().await {
                tracing::error!(
                    executable = ?executable_path,
                    error = %e,
                    "⚙️ Failed to wait for process after kill"
                );
            }

            return Err(Error::Timeout {
                operation: format!("executing command: {}", executable_path.display()),
                duration: timeout,
            });
        }
    };

    tracing::debug!(
        executable = ?executable_path,
        exit_code = exit_status.code().unwrap_or(-1),
        success = exit_status.success(),
        "⚙️ Process completed"
    );

    // Convert the buffers to Strings (lossy to avoid errors on non-UTF8 output)
    let stdout = String::from_utf8_lossy(&stdout).to_string();
    let stderr = String::from_utf8_lossy(&stderr).to_string();
    let code = exit_status.code().unwrap_or(-1);

    tracing::debug!(
        executable = ?executable_path,
        exit_code = code,
        stdout_len = stdout.len(),
        stderr_len = stderr.len(),
        "⚙️ Command output captured"
    );

    if exit_status.success() {
        tracing::debug!(
            executable = ?executable_path,
            exit_code = code,
            "✅ Command execution succeeded"
        );

        return Ok(ProcessOutput { stdout, stderr, code });
    }

    tracing::warn!(
        executable = ?executable_path,
        exit_code = code,
        stderr_preview = %stderr.chars().take(STDERR_PREVIEW_CHARS).collect::<String>(),
        "⚙️ Command execution failed"
    );

    Err(Error::CommandFailed {
        command: executable_path.display().to_string(),
        exit_code: code,
        stderr,
    })
}
// LCOV_EXCL_STOP

/// Reads a stream to its end.
///
/// # Arguments
///
/// * `stream` - The stdout or stderr of a process, if it is piped
/// * `on_line` - Receiver of the lines, which are then not returned
///
/// # Errors
///
/// Returns an IO error if reading fails
async fn read_stream<R>(stream: Option<R>, on_line: Option<LineCallback<'_>>) -> std::io::Result<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut buffer = Vec::new();
    let Some(stream) = stream else {
        return Ok(buffer);
    };
    let mut reader = tokio::io::BufReader::new(stream);
    match on_line {
        None => {
            reader.read_to_end(&mut buffer).await?;
        }
        Some(mut on_line) => {
            while reader.read_until(b'\n', &mut buffer).await? > 0 {
                on_line(String::from_utf8_lossy(&buffer).trim_end());
                buffer.clear();
            }
        }
    }
    Ok(buffer)
}

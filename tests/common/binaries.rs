//! Shell scripts standing in for the yt-dlp and ffmpeg executables.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use yt_dlp::client::deps::Libraries;

/// Writes an executable shell script and returns its path.
pub fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod script");
    path
}

/// Fake executables that log their arguments, one per line, to `yt-dlp.log` and `ffmpeg.log`.
///
/// yt-dlp prints `json`; ffmpeg writes a small file at its last argument.
pub fn logging_libraries(dir: &Path, json: &str) -> Libraries {
    let json_path = dir.join("output.json");
    std::fs::write(&json_path, json).expect("write json");

    let youtube = format!(
        r#"printf '%s\n' "$@" >> '{0}/yt-dlp.log'; cat '{1}'"#,
        dir.display(),
        json_path.display()
    );
    let ffmpeg = format!(
        r#"printf '%s\n' "$@" >> '{}/ffmpeg.log'; for last; do :; done; echo media > "$last""#,
        dir.display()
    );
    Libraries::new(script(dir, "yt-dlp", &youtube), script(dir, "ffmpeg", &ffmpeg))
}

/// Arguments received so far by the fake executable `name`.
pub fn logged_args(dir: &Path, name: &str) -> Vec<String> {
    let log = std::fs::read_to_string(dir.join(format!("{name}.log"))).unwrap_or_default();
    log.lines().map(str::to_string).collect()
}

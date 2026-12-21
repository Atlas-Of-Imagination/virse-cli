use super::invalid;
use serde_json::Value;
use std::{io::Write, process::Command};
use virse_api::Result;

/// A seekable snapshot handles MP4 files with the movie header after the media data.
pub(crate) fn inspect_video(bytes: &[u8], ext: &str) -> Result<(&'static str, u32, u32, f64)> {
    let mime = match ext {
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => return Err(invalid("Expected an MP4, MOV or WebM video")),
    };
    if bytes.is_empty() || bytes.len() > 200 * 1024 * 1024 {
        return Err(invalid("Cover video must contain 1 byte to 200 MiB"));
    }
    let mut snapshot = tempfile::NamedTempFile::new().map_err(crate::storage::io_error)?;
    snapshot
        .write_all(bytes)
        .map_err(crate::storage::io_error)?;
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm",
            "-select_streams",
            "V:0",
            "-show_entries",
            "stream=width,height,duration:format=duration,format_name",
            "-of",
            "json",
            "-i",
        ])
        .arg(snapshot.path())
        .output()
        .map_err(|_| invalid("Video inspection requires ffprobe on PATH (install FFmpeg)"))?;
    let unreadable = || invalid("Cannot read the cover video format, dimensions or duration");
    if !output.status.success() {
        return Err(unreadable());
    }
    let probe: Value = serde_json::from_slice(&output.stdout).map_err(|_| unreadable())?;
    let format = &probe["format"];
    let stream = &probe["streams"][0];
    let expected = if ext == "webm" { "webm" } else { "mov" };
    if !format["format_name"]
        .as_str()
        .is_some_and(|s| s.split(',').any(|name| name == expected))
    {
        return Err(unreadable());
    }
    let dimension = |key: &str| {
        stream[key]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .ok_or_else(unreadable)
    };
    let seconds = [&format["duration"], &stream["duration"]]
        .into_iter()
        .filter_map(|v| v.as_str()?.parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n > 0.0)
        .reduce(f64::max)
        .ok_or_else(unreadable)?;
    if seconds > 30.0 {
        return Err(invalid(format!(
            "Cover video exceeds 30 seconds ({seconds} s)"
        )));
    }
    Ok((mime, dimension("width")?, dimension("height")?, seconds))
}

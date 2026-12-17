//! Local cover inspection. The upload caller uses the exact bytes that passed inspection.
mod html;
mod image;
mod video;

use clap::{Args, ValueEnum};
use serde_json::{Value, json};
use std::path::PathBuf;
use virse_api::{AssetUploadFile, Error, Result};

pub(crate) use image::image_mime;
pub(crate) use video::inspect_video;

const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy, ValueEnum, PartialEq)]
enum Kind {
    Image,
    Video,
    Html,
}

#[derive(Args)]
pub struct Input {
    /// Local file. Video formats are MP4, MOV and WebM.
    file: PathBuf,
    /// Defaults to the file extension, with image as the fallback.
    #[arg(long = "type", visible_alias = "kind", value_enum)]
    kind: Option<Kind>,
    /// Static HTTPS image URL. Required for HTML and optional for video.
    #[arg(long, visible_alias = "poster-url")]
    poster: Option<String>,
    /// JSON file containing an array of {id, name, src} for HTML {{asset:id}} references.
    #[arg(long, value_name = "JSON_FILE")]
    assets: Option<PathBuf>,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new("INVALID_INPUT", message)
}

pub(crate) fn https(value: &str) -> bool {
    value.starts_with("https://")
        && value.chars().count() <= 2048
        && !value
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        && url::Url::parse(value).is_ok_and(|url| {
            url.has_host() && url.username().is_empty() && url.password().is_none()
        })
}

impl Input {
    pub(crate) fn inspect(&self, image_limit_mib: u64) -> Result<(Value, Option<AssetUploadFile>)> {
        let ext = self
            .file
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let kind = self.kind.unwrap_or(match ext.as_str() {
            "html" | "htm" => Kind::Html,
            "mp4" | "webm" | "mov" => Kind::Video,
            _ => Kind::Image,
        });
        if self.assets.is_some() && kind != Kind::Html {
            return Err(invalid("--assets is only valid for HTML"));
        }
        if let Some(poster) = &self.poster
            && (kind == Kind::Image || !https(poster))
        {
            return Err(invalid(
                "--poster must be an HTTPS image URL for a video or HTML cover",
            ));
        }
        let limit = match kind {
            Kind::Html => 2,
            Kind::Video => 200,
            Kind::Image => image_limit_mib,
        };
        let bytes = crate::resource_upload::read_file(&self.file, limit * MIB, false)?;
        let mut report = json!({"valid":true, "bytes":bytes.len()});
        if kind == Kind::Html {
            let poster = self
                .poster
                .as_deref()
                .ok_or_else(|| invalid("HTML requires --poster HTTPS_URL"))?;
            report["type"] = json!("html");
            report["showcase"] = html::showcase(bytes, poster, self.assets.as_deref())?;
            return Ok((report, None));
        }
        let filename = self
            .file
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
            .ok_or_else(|| {
                invalid("Cover filename must be nonempty UTF-8 text without control characters")
            })?;
        let (mime, width, height) = if kind == Kind::Video {
            let (mime, width, height, seconds) = inspect_video(&bytes, &ext)?;
            report["type"] = json!("video");
            report["durationSeconds"] = json!(seconds);
            if let Some(poster) = &self.poster {
                report["poster"] = json!(poster);
            }
            (mime, width, height)
        } else {
            let mime = image_mime(&bytes)?;
            let (width, height) = image::dimensions(&bytes, mime)?;
            report["type"] = json!("image");
            (mime, width, height)
        };
        let ratio = f64::from(width) / f64::from(height);
        report["mime"] = json!(mime);
        report["width"] = json!(width);
        report["height"] = json!(height);
        report["ratio"] = json!(ratio);
        if !(0.9..=2.1).contains(&ratio) {
            report["warning"] = json!("aspectRatioExtreme");
        } else if (f64::from(width) - f64::from(height) * 4.0 / 3.0).abs() > 1.0 {
            report["warning"] = json!("aspectRatioCrop");
        }
        let mut file = AssetUploadFile::new(filename, bytes);
        file.mime_type = Some(mime.into());
        Ok((report, Some(file)))
    }
}

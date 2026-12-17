use super::{MIB, https, invalid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path};
use virse_api::Result;

// The publishing service appends this script after expanding every asset token.
const READY_SCRIPT: &str = "<script>window.addEventListener('load',function(){parent.postMessage('virse:showcase-ready','*')},{once:true})</script>";
const MAX_HTML: usize = 2 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
struct Asset {
    id: String,
    name: String,
    src: String,
}

fn trusted(src: &str) -> bool {
    let bucket = std::env::var("GCS_BUCKET").unwrap_or_else(|_| "virse-images".into());
    if !https(src)
        || !(src.starts_with("https://ik.imagekit.io/virse/")
            || src.starts_with(&format!("https://storage.googleapis.com/{bucket}/")))
        || src.contains(['<', '>', '"', '\'', '`', '{', '}', '(', ')'])
    {
        return false;
    }
    // Inspect the raw path before URL parsing can normalize away parent segments.
    let path = src
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .replace("%2e", ".")
        .replace("%2f", "/");
    !path.ends_with('/') && !path.split('/').any(|s| matches!(s, "." | ".."))
}

pub(super) fn showcase(bytes: Vec<u8>, poster: &str, assets_file: Option<&Path>) -> Result<Value> {
    let source = String::from_utf8(bytes).map_err(|_| invalid("HTML must be UTF-8"))?;
    if source.trim().is_empty() || source.contains('\0') {
        return Err(invalid("HTML must be nonempty text without NUL"));
    }
    let assets: Vec<Asset> = match assets_file {
        None => vec![],
        Some(path) => {
            serde_json::from_slice(&crate::resource_upload::read_file(path, 2 * MIB, false)?)
                .map_err(|_| invalid("--assets requires a JSON array of {id, name, src}"))?
        }
    };
    let mut urls = HashMap::new();
    for asset in &assets {
        if !(1..=64).contains(&asset.id.len())
            || !asset
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || urls.insert(asset.id.as_str(), asset.src.as_str()).is_some()
        {
            return Err(invalid(
                "HTML asset IDs must be unique and match [A-Za-z0-9_-]{1,64}",
            ));
        }
        if asset.name.trim().is_empty() || asset.name.contains('\0') || !trusted(&asset.src) {
            return Err(invalid(format!(
                "HTML asset {} needs a name and a trusted Virse HTTPS URL",
                asset.id
            )));
        }
    }
    let mut size = source.len() + READY_SCRIPT.len();
    for token in source.split("{{asset:").skip(1) {
        let (id, _) = token
            .split_once("}}")
            .ok_or_else(|| invalid("Unclosed HTML asset reference"))?;
        let url = urls
            .get(id)
            .ok_or_else(|| invalid("Invalid or unknown HTML asset reference"))?;
        size = size - ("{{asset:}}".len() + id.len()) + url.len();
        if size > MAX_HTML {
            return Err(invalid(
                "Published HTML exceeds 2 MiB after asset expansion",
            ));
        }
    }
    if size > MAX_HTML {
        return Err(invalid(
            "Published HTML exceeds 2 MiB including its ready signal",
        ));
    }
    Ok(json!({"type":"html", "html":{"source":source,"assets":assets,"poster":poster}}))
}

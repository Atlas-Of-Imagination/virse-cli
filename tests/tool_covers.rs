mod support;
use axum::{
    Json, Router,
    body::Bytes,
    http::HeaderMap,
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use std::{fs, path::Path, process::Output};
use support::*;

const POSTER: &str = "https://cdn.example/poster.png";
const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

fn offline(root: &Path, args: &[&str]) -> tokio::process::Command {
    let mut cmd = command(root, "not a backend URL", &["tool", "cover", "validate"]);
    cmd.current_dir(root)
        .args(args)
        .env_remove("VIRSE_API_TOKEN")
        .env("VIRSE_CONFIG_DIR", "");
    cmd
}
fn invalid(out: Output) {
    assert_eq!(error(&out)["error"]["code"], "INVALID_INPUT");
    assert_eq!(out.status.code(), Some(2));
}

#[tokio::test]
async fn creator_image_upload_preserves_filename_multipart_and_cover_url() {
    let app = Router::new()
        .route("/client-compatibility", get(|| async { Json(json!({"minimum_contract_version":1,"require_web_version":false,"policy_id":"covers"})) }))
        .route("/skills/cover/upload", post(|headers: HeaderMap, body: Bytes| async move {
            assert_eq!(headers["authorization"], "Bearer virse_sk_workflow_test");
            let text = String::from_utf8_lossy(&body);
            assert!(text.contains("name=\"cover\"; filename=\"original\""));
            assert!(text.to_lowercase().contains("content-type: image/png"));
            Json(json!({"coverUrl": POSTER}))
        }));
    let (base, server) = serve(app).await;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("original");
    fs::write(&path, STANDARD.decode(PNG).unwrap()).unwrap();
    let report = value(&offline(root.path(), &["original"]).output().await.unwrap());
    assert_eq!(report["width"], 1);
    assert_eq!(report["height"], 1);
    assert_eq!(report["mime"], "image/png");
    let args = ["tool", "cover", "upload", path.to_str().unwrap()];
    assert_eq!(
        value(&run(root.path(), &base, &args).await),
        json!({"coverUrl":POSTER})
    );
    fs::write(&path, "<html>fake PNG</html>").unwrap();
    invalid(run(root.path(), &base, &args).await);
    fs::write(&path, b"\x89PNG\r\n\x1a\n").unwrap();
    invalid(offline(root.path(), &["original"]).output().await.unwrap());
    fs::File::create(&path)
        .unwrap()
        .set_len(10 * 1024 * 1024 + 1)
        .unwrap();
    invalid(offline(root.path(), &["original"]).output().await.unwrap());
    server.abort();
}

#[tokio::test]
async fn html_preserves_editable_source_and_checks_poster_tokens_and_asset_urls_offline() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = "<img src='{{asset:photo}}'><p>预览</p>";
    let asset = json!({"id":"photo", "name":"图", "src":"https://ik.imagekit.io/virse/card.jpg"});
    let args = ["card.html", "--poster", POSTER, "--assets", "assets.json"];
    fs::write(root.join("card.html"), source).unwrap();
    fs::write(root.join("assets.json"), json!([asset]).to_string()).unwrap();
    let out = value(&offline(root, &args).output().await.unwrap());
    assert_eq!(
        out["showcase"],
        json!({"type":"html","html":{"source":source,"poster":POSTER,"assets":[asset]}})
    );
    for args in [
        vec!["card.html"],
        vec!["card.html", "--poster", "http://cdn.test/a.png"],
        vec!["card.html", "--poster", POSTER],
    ] {
        invalid(offline(root, &args).output().await.unwrap());
    }
    for assets in [
        json!([asset, asset]),
        json!([{"id":"photo","name":"x","src":"https://elsewhere.example/out.png"}]),
        json!([{"id":"photo","name":"x","src":"https://ik.imagekit.io/virse/%2e%2e/out.png"}]),
    ] {
        fs::write(root.join("assets.json"), assets.to_string()).unwrap();
        invalid(offline(root, &args).output().await.unwrap());
    }
    for bytes in [vec![0xff], vec![0], vec![b' '], vec![b'x'; 2 * 1024 * 1024]] {
        fs::write(root.join("card.html"), bytes).unwrap();
        invalid(
            offline(root, &["card.html", "--poster", POSTER])
                .output()
                .await
                .unwrap(),
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn video_duration_comes_from_the_probe_and_fails_closed() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let probe = root.join("ffprobe");
    fs::write(
        &probe,
        "#!/bin/sh\nfor input do :; done\n/bin/cat \"$input\"\n",
    )
    .unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o700)).unwrap();
    for duration in ["30.000000", "30.000001", "0", "NaN", "N/A"] {
        let meta = json!({"format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2", "duration":duration},"streams":[{"width":1920,"height":1080}]});
        fs::write(root.join("clip.mp4"), meta.to_string()).unwrap();
        let out = offline(root, &["clip.mp4", "--type", "video"])
            .env("PATH", root)
            .output()
            .await
            .unwrap();
        if duration == "30.000000" {
            let report = value(&out);
            assert_eq!(report["durationSeconds"], 30.0);
            assert_eq!(report["warning"], "aspectRatioCrop");
        } else {
            invalid(out);
        }
    }
    fs::File::create(root.join("clip.mp4"))
        .unwrap()
        .set_len(200 * 1024 * 1024 + 1)
        .unwrap();
    invalid(offline(root, &["clip.mp4"]).output().await.unwrap());
}

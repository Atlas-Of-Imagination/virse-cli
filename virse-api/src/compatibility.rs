use crate::{Client, Error, Result};
use serde_json::{Value, json};
use std::time::Duration;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

pub const CONTRACT_VERSION: u32 = 1;
const COMPATIBILITY_TIMEOUT: Duration = Duration::from_secs(15);

fn check_failed() -> Error {
    Error::new(
        "COMPATIBILITY_CHECK_FAILED",
        "Cannot verify backend compatibility; no business request was sent.",
    )
}

fn request_failed(cause: reqwest::Error) -> Error {
    if !cause.is_timeout() {
        return check_failed();
    }
    let mut error = check_failed();
    error.message = format!(
        "Backend compatibility check timed out ({}s limit). No business request was sent. Check your network or proxy and try again.",
        COMPATIBILITY_TIMEOUT.as_secs()
    );
    error.details = Some(Box::new(json!({
        "reason": "timeout",
        "timeout_seconds": COMPATIBILITY_TIMEOUT.as_secs(),
    })));
    error
}

pub(crate) fn is_upgrade_response(
    response: &tokio_tungstenite::tungstenite::http::Response<Option<Vec<u8>>>,
) -> bool {
    response.status().as_u16() == 409
        && response
            .body()
            .as_ref()
            .and_then(|b| serde_json::from_slice::<Value>(b).ok())
            .is_some_and(|v| {
                v["code"] == "CLIENT_UPGRADE_REQUIRED"
                    || v["error"]["code"] == "CLIENT_UPGRADE_REQUIRED"
            })
}
/// 发行检查不带业务 Token，不跟随重定向，失败不影响业务。
pub async fn latest_cli_version() -> Option<String> {
    let check = async {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("virse-cli-update")
            .build()
            .ok()?;
        let response = http
            .get("https://api.github.com/repos/Atlas-Of-Imagination/virse-cli/releases/latest")
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let value: Value = response.json().await.ok()?;
        if value["draft"] != false || value["prerelease"] != false {
            return None;
        }
        value["tag_name"].as_str().map(str::to_owned)
    };
    tokio::time::timeout(Duration::from_secs(2), check)
        .await
        .ok()
        .flatten()
}
pub fn upgrade_error(minimum: Option<u64>) -> Error {
    let mut error = Error::new(
        "CLIENT_UPGRADE_REQUIRED",
        "Please update Virse CLI to continue.",
    );
    error.status = Some(409);
    error.details = Some(Box::new(json!({"minimum_contract_version": minimum})));
    error
}
pub(crate) fn check_text(text: &str) -> Result<()> {
    if let Ok(value) = serde_json::from_str::<Value>(text)
        && (value["code"] == "CLIENT_UPGRADE_REQUIRED"
            || value["type"] == "client_upgrade_required")
    {
        return Err(upgrade_error(value["minimum_contract_version"].as_u64()));
    }
    Ok(())
}
pub(crate) fn check_close(frame: Option<&CloseFrame>) -> Result<()> {
    if frame.is_some_and(|f| u16::from(f.code) == 4409) {
        return Err(upgrade_error(None));
    }
    Ok(())
}
impl Client {
    pub(crate) async fn ensure_compatibility(&self) -> Result<()> {
        if self.cli_contract.is_some() {
            self.compatibility_checked
                .get_or_try_init(|| self.check_compatibility())
                .await?;
        }
        Ok(())
    }
    pub async fn check_compatibility(&self) -> Result<()> {
        let response = self
            .http
            .get(
                self.url("client-compatibility")
                    .map_err(|_| check_failed())?,
            )
            .timeout(COMPATIBILITY_TIMEOUT)
            .send()
            .await
            .map_err(request_failed)?;
        if !response.status().is_success() {
            return Err(check_failed());
        }
        let value: Value = response.json().await.map_err(request_failed)?;
        let minimum = value["minimum_contract_version"]
            .as_u64()
            .filter(|v| *v > 0 && *v <= 999_999_999)
            .ok_or_else(check_failed)?;
        if !value["require_web_version"].is_boolean()
            || value["policy_id"]
                .as_str()
                .is_none_or(|s| s.is_empty() || s.len() > 128)
        {
            return Err(check_failed());
        }
        if self.cli_contract.is_some_and(|v| u64::from(v) < minimum) {
            return Err(upgrade_error(Some(minimum)));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn socket_upgrade_is_terminal() {
        let error =
            check_text(r#"{"type":"client_upgrade_required","minimum_contract_version":2}"#)
                .unwrap_err();
        assert_eq!(error.code, "CLIENT_UPGRADE_REQUIRED");
        assert!(!error.retryable);
        let frame = CloseFrame {
            code: 4409.into(),
            reason: "upgrade".into(),
        };
        assert!(check_close(Some(&frame)).is_err());
        assert!(check_text(r#"{"type":"pong"}"#).is_ok());
    }
}

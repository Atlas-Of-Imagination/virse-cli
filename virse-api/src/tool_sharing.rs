//! User tool sharing. The current workspace and the team receiving a share are distinct.
use crate::tool_types::{invalid, validate_tool_id};
use crate::{Client, Error, Result, ToolListOptions, ToolView};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use url::Url;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum TeamSharePolicy {
    None,
    All,
    Selected(Vec<Uuid>),
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ToolLabel {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ToolLabels {
    pub labels: Vec<ToolLabel>,
    pub assignments: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub layout: Value,
}

impl ToolLabels {
    pub fn resolve(&self, name_or_id: &str) -> Result<&str> {
        let name = normalize_label(name_or_id).to_lowercase();
        let mut matches = self
            .labels
            .iter()
            .filter(|label| label.id == name_or_id || label.name.to_lowercase() == name);
        let label = matches
            .next()
            .ok_or_else(|| invalid("Unknown workspace tag. Run tool team tags list"))?;
        if matches.next().is_some() {
            return Err(invalid("Ambiguous workspace tag. Specify its ID"));
        }
        Ok(&label.id)
    }
}

fn normalize_label(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn label_name(name: &str) -> Result<String> {
    let name = normalize_label(name);
    if name.is_empty() || name.chars().count() > 20 || name.contains('\0') {
        return Err(invalid("A tag must contain 1 to 20 characters"));
    }
    Ok(name)
}

fn valid_token(token: &str) -> bool {
    (8..=64).contains(&token.len())
        && token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

/// Extract the frontend's toolShare token locally. Never send credentials to a pasted URL.
fn share_token(input: &str) -> Result<String> {
    let input = input.trim();
    if valid_token(input) {
        return Ok(input.to_owned());
    }
    let bad_link = || invalid("Expected a tool share token or /workspace/tools?toolShare=... link");
    let url = if input.starts_with("/workspace/tools") {
        Url::parse(&format!("https://share.invalid{input}"))
    } else {
        Url::parse(input)
    }
    .map_err(|_| bad_link())?;
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path().trim_end_matches('/') != "/workspace/tools"
    {
        return Err(bad_link());
    }
    let mut values = url.query_pairs().filter(|(k, _)| k == "toolShare");
    let (_, value) = values.next().ok_or_else(bad_link)?;
    if values.next().is_some() || !valid_token(value.trim()) {
        return Err(bad_link());
    }
    Ok(value.trim().to_owned())
}

fn with_link(mut state: Value, id: &str) -> Result<Value> {
    if state["skillId"] != id || !state["enabled"].is_boolean() {
        return Err(Error::protocol());
    }
    if state["enabled"] == true {
        let token = state["token"]
            .as_str()
            .filter(|token| valid_token(token))
            .ok_or_else(Error::protocol)?;
        let link = format!("/workspace/tools?toolShare={token}");
        state["linkUrl"] = json!(link);
    }
    Ok(state)
}

impl Client {
    async fn tool_sharing_post(
        &self,
        path: &str,
        org: Option<Uuid>,
        mut body: Value,
    ) -> Result<Value> {
        body["organizationId"] = json!(org);
        self.request(Method::POST, path, &[], Some(body), None)
            .await
    }

    /// Create an independent editable tool from the caller's visible release.
    pub async fn clone_tool(&self, id: &str, org: Option<Uuid>) -> Result<Value> {
        validate_tool_id(id)?;
        self.tool_sharing_post("skills/fork", org, json!({"skillId":id}))
            .await
    }

    pub async fn tool_share_state(&self, id: &str, org: Option<Uuid>) -> Result<Value> {
        validate_tool_id(id)?;
        let state = self
            .tool_sharing_post("skills/share/link", org, json!({"skillId":id}))
            .await?;
        with_link(state, id)
    }

    /// Omit the policy on link-only changes so the server preserves the current authorization.
    pub async fn set_tool_sharing(
        &self,
        id: &str,
        org: Option<Uuid>,
        enabled: Option<bool>,
        policy: Option<&TeamSharePolicy>,
    ) -> Result<Value> {
        validate_tool_id(id)?;
        let mut body = json!({"skillId":id});
        if let Some(enabled) = enabled {
            body["enabled"] = json!(enabled);
        } else if policy.is_none() {
            return Err(invalid("Specify a link state or a sharing policy"));
        }
        if let Some(policy) = policy {
            let (scope, ids): (&str, &[Uuid]) = match policy {
                TeamSharePolicy::None => ("none", &[]),
                TeamSharePolicy::All => ("all", &[]),
                TeamSharePolicy::Selected(ids) if !ids.is_empty() => ("selected", ids),
                TeamSharePolicy::Selected(_) => return Err(invalid("Select at least one team")),
            };
            body["teamShareScope"] = json!(scope);
            body["allowedTeamIds"] = json!(ids);
        }
        let state = self
            .tool_sharing_post("skills/share/toggle", org, body)
            .await?;
        if enabled.is_some_and(|enabled| state["enabled"].as_bool() != Some(enabled)) {
            return Err(Error::protocol());
        }
        with_link(state, id)
    }

    pub async fn claim_tool_share(&self, input: &str, org: Option<Uuid>) -> Result<Value> {
        let token = share_token(input)?;
        self.tool_sharing_post("skills/share/resolve", org, json!({"token":token}))
            .await
    }

    pub async fn search_tool_share_teams(
        &self,
        org: Option<Uuid>,
        query: Option<&str>,
    ) -> Result<Value> {
        self.tool_sharing_post("skills/share/teams/search", org, json!({"query":query}))
            .await
    }

    pub async fn tool_team_options(&self, id: &str, org: Option<Uuid>) -> Result<Value> {
        validate_tool_id(id)?;
        self.tool_sharing_post("skills/share/team/options", org, json!({"skillId":id}))
            .await
    }

    /// Without a target the creator publishes to the tool's own team. With a target the
    /// server creates a team reference under the author's sharing policy.
    pub async fn share_tool_to_team(
        &self,
        id: &str,
        org: Option<Uuid>,
        target: Option<Uuid>,
        labels: Option<&[String]>,
    ) -> Result<Value> {
        validate_tool_id(id)?;
        let mut body = json!({"skillId":id});
        let (path, label_key) = if let Some(target) = target {
            body["targetOrgId"] = json!(target);
            ("skills/share/team", "labelNames")
        } else {
            if org.is_none() {
                return Err(invalid("Publishing to the home team requires --org"));
            }
            body["accessScope"] = json!("team");
            ("skills/creator/update", "teamLabelNames")
        };
        if let Some(names) = labels {
            body[label_key] = json!(
                names
                    .iter()
                    .map(|n| label_name(n))
                    .collect::<Result<Vec<_>>>()?
            );
        }
        self.tool_sharing_post(path, org, body).await
    }

    /// Revoke only the reference to a specific target team. Home publication uses set_tool_scope.
    pub async fn revoke_tool_team_share(
        &self,
        id: &str,
        org: Option<Uuid>,
        target: Uuid,
    ) -> Result<Value> {
        validate_tool_id(id)?;
        self.tool_sharing_post(
            "skills/share/team/revoke",
            org,
            json!({"skillId":id,"targetOrgId":target}),
        )
        .await
    }

    pub async fn retry_tool_team_moderation(
        &self,
        id: &str,
        org: Option<Uuid>,
        target: Option<Uuid>,
    ) -> Result<Value> {
        validate_tool_id(id)?;
        let mut body = json!({"skillId":id});
        if let Some(target) = target {
            body["targetOrgId"] = json!(target);
        }
        self.tool_sharing_post("skills/team/moderation/retry", org, body)
            .await
    }

    pub async fn team_tools(
        &self,
        org: Uuid,
        query: Option<&str>,
        locale: &str,
        tag: Option<&str>,
    ) -> Result<Value> {
        let mut page = self
            .tools(
                ToolView::Store,
                &ToolListOptions {
                    organization_id: Some(org),
                    category_id: Some("custom".into()),
                    query: query.map(str::to_owned),
                    locale: locale.into(),
                    ..Default::default()
                },
            )
            .await?;
        if let Some(tag) = tag {
            // Workspace labels are assigned separately from the tool's marketplace tags.
            let state = self.tool_labels(org).await?;
            let label = state.resolve(tag)?;
            let skills = page["skills"].as_array_mut().ok_or_else(Error::protocol)?;
            if skills.iter().any(|skill| !skill["id"].is_string()) {
                return Err(Error::protocol());
            }
            skills.retain(|skill| {
                skill["id"]
                    .as_str()
                    .and_then(|id| state.assignments.get(id))
                    .is_some_and(|ids| ids.iter().any(|id| id == label))
            });
        }
        Ok(page)
    }

    pub async fn tool_labels(&self, org: Uuid) -> Result<ToolLabels> {
        let state = self
            .tool_sharing_post("skills/labels/state", Some(org), json!({}))
            .await?;
        serde_json::from_value(state).map_err(|_| Error::protocol())
    }

    pub async fn create_tool_label(&self, org: Uuid, name: &str) -> Result<Value> {
        self.tool_sharing_post(
            "skills/labels/create",
            Some(org),
            json!({"name":label_name(name)?}),
        )
        .await
    }

    pub async fn rename_tool_label(&self, org: Uuid, label_id: &str, name: &str) -> Result<Value> {
        self.tool_sharing_post(
            "skills/labels/rename",
            Some(org),
            json!({"labelId":label_id,"name":label_name(name)?}),
        )
        .await
    }

    pub async fn delete_tool_label(&self, org: Uuid, label_id: &str) -> Result<Value> {
        self.tool_sharing_post(
            "skills/labels/delete",
            Some(org),
            json!({"labelId":label_id}),
        )
        .await
    }

    /// Apply only changes relative to the selection seen by the caller, preserving concurrent additions.
    pub async fn assign_tool_labels(
        &self,
        org: Uuid,
        id: &str,
        label_ids: &[String],
        base: &[String],
    ) -> Result<Value> {
        validate_tool_id(id)?;
        self.tool_sharing_post(
            "skills/labels/assign",
            Some(org),
            json!({
                "skillId":id,"labelIds":label_ids,"baseLabelIds":base
            }),
        )
        .await
    }
}

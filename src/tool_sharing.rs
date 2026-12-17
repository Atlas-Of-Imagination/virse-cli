use crate::{required, tools::mutation_error};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Value, json};
use uuid::Uuid;
use virse_api::{
    Client, Error, Result, ToolScope, normalize_backend, tool_sharing::TeamSharePolicy,
};

#[derive(Subcommand)]
pub enum Sharing {
    /// Copy a visible published tool into your library as an independent, editable tool.
    Clone { id: String },
    /// Manage permanent tool links and permission to reshare into teams.
    Share {
        #[command(subcommand)]
        command: Share,
    },
    /// Publish or share tools to teams, manage labels and inspect moderation.
    Team {
        #[command(subcommand)]
        command: Team,
    },
}

#[derive(Subcommand)]
pub enum Share {
    /// Enable the permanent link. Existing team permissions are preserved unless specified.
    Create {
        id: String,
        #[command(flatten)]
        policy: Policy,
        /// Compose an absolute link using this browser origin. Defaults to a relative URL.
        #[arg(long)]
        web_origin: Option<String>,
    },
    /// Block new claims. Existing grants and the permanent token remain valid.
    Revoke { id: String },
    /// Claim a /workspace/tools?toolShare=... link or its token in this workspace.
    Claim {
        #[arg(allow_hyphen_values = true)]
        link_or_token: String,
    },
    /// Read sharing state or change team permissions without changing link availability.
    Policy {
        id: String,
        #[command(flatten)]
        policy: Policy,
    },
    /// Search teams by name or exact UUID. Omit the query to list joined teams.
    Search {
        #[arg(long)]
        query: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Scope {
    None,
    All,
    Selected,
}

#[derive(Args)]
#[group(id = "team_share_policy")]
pub struct Policy {
    #[arg(long, value_enum, visible_alias = "team-share-scope")]
    scope: Option<Scope>,
    /// Team UUID for --scope selected. Repeat for each authorized team.
    #[arg(long, requires = "scope", visible_alias = "team-id")]
    team: Vec<Uuid>,
}

impl Policy {
    fn api(&self) -> Result<Option<TeamSharePolicy>> {
        Ok(match (self.scope, self.team.is_empty()) {
            (None, true) => None,
            (Some(Scope::None), true) => Some(TeamSharePolicy::None),
            (Some(Scope::All), true) => Some(TeamSharePolicy::All),
            (Some(Scope::Selected), false) => Some(TeamSharePolicy::Selected(self.team.clone())),
            _ => {
                return Err(Error::new(
                    "INVALID_INPUT",
                    "Use --scope selected with one or more --team UUIDs",
                ));
            }
        })
    }
}

#[derive(Subcommand)]
pub enum Team {
    /// Show eligible teams, existing shares, default labels and per-team moderation.
    Available { id: String },
    /// Publish your own tool in --org, or share a reference to --target-org.
    Share {
        id: String,
        #[arg(long)]
        target_org: Option<Uuid>,
        /// Label name to apply on publication. Repeat for multiple labels.
        #[arg(long)]
        tag: Vec<String>,
        /// Submit an empty list instead of inheriting default labels.
        #[arg(long, conflicts_with = "tag")]
        no_tags: bool,
    },
    /// Withdraw your publication in --org, or revoke a specific --target-org reference.
    Unshare {
        id: String,
        #[arg(long)]
        target_org: Option<Uuid>,
    },
    /// List tools in --org, optionally filtered by a workspace label name or ID.
    List {
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        query: Option<String>,
        #[arg(long, default_value = "zh", value_parser = ["zh", "en"])]
        locale: String,
    },
    /// Manage shared workspace labels and assignments in --org.
    Tags {
        #[command(subcommand)]
        command: Option<Tags>,
    },
    /// Read tool details and moderation, or inspect one eligible target team.
    Status {
        id: String,
        #[arg(long)]
        target_org: Option<Uuid>,
    },
    /// Retry moderation once. Specify --target-org only for a shared reference.
    Retry {
        id: String,
        #[arg(long)]
        target_org: Option<Uuid>,
    },
}

#[derive(Subcommand)]
pub enum Tags {
    /// Show workspace labels, assignments and your tab layout.
    List,
    Create {
        name: String,
    },
    Rename {
        label_id: String,
        name: String,
    },
    /// Delete the label from all tools in the workspace.
    Delete {
        label_id: String,
    },
    /// Set a tool's label selection by existing label names or IDs.
    Set {
        id: String,
        /// Repeat for each label to keep.
        #[arg(long, required_unless_present = "clear")]
        tag: Vec<String>,
        /// Remove all current labels from this tool.
        #[arg(long, conflicts_with = "tag")]
        clear: bool,
    },
}

pub async fn run(command: &Sharing, client: &Client, org: Option<Uuid>) -> Result<Value> {
    match command {
        Sharing::Clone { id } => client.clone_tool(id, org).await.map_err(mutation_error),
        Sharing::Share { command } => share(command, client, org).await,
        Sharing::Team { command } => team(command, client, org).await,
    }
}

async fn share(command: &Share, client: &Client, org: Option<Uuid>) -> Result<Value> {
    match command {
        Share::Create {
            id,
            policy,
            web_origin,
        } => {
            let origin = web_origin.as_deref().map(normalize_backend).transpose()?;
            let mut state = client
                .set_tool_sharing(id, org, Some(true), policy.api()?.as_ref())
                .await
                .map_err(mutation_error)?;
            if let (Some(origin), Some(path)) = (origin, state["linkUrl"].as_str()) {
                let link = format!("{}{path}", origin.trim_end_matches('/'));
                state["linkUrl"] = json!(link);
            }
            Ok(state)
        }
        Share::Revoke { id } => client
            .set_tool_sharing(id, org, Some(false), None)
            .await
            .map_err(mutation_error),
        Share::Claim { link_or_token } => client
            .claim_tool_share(link_or_token, org)
            .await
            .map_err(mutation_error),
        Share::Policy { id, policy } => match policy.api()? {
            None => client.tool_share_state(id, org).await,
            Some(policy) => client
                .set_tool_sharing(id, org, None, Some(&policy))
                .await
                .map_err(mutation_error),
        },
        Share::Search { query } => client.search_tool_share_teams(org, query.as_deref()).await,
    }
}

async fn team(command: &Team, client: &Client, org: Option<Uuid>) -> Result<Value> {
    match command {
        Team::Available { id } => client.tool_team_options(id, org).await,
        Team::Share {
            id,
            target_org,
            tag,
            no_tags,
        } => {
            let names = (*no_tags || !tag.is_empty()).then_some(tag.as_slice());
            let mut result = client
                .share_tool_to_team(id, org, *target_org, names)
                .await
                .map_err(mutation_error)?;
            if let Some(target) = target_org
                && result["shareKind"] == "home"
            {
                result["withdrawal"] = json!({"organizationId":target, "instruction":"This is a home publication. The author can use tool team unshare in that team without --target-org."});
            }
            Ok(result)
        }
        Team::Unshare { id, target_org } => match target_org {
            Some(target) => client.revoke_tool_team_share(id, org, *target).await,
            None => {
                client
                    .set_tool_scope(id, Some(required(org, "org")?), ToolScope::Personal)
                    .await
            }
        }
        .map_err(mutation_error),
        Team::List { tag, query, locale } => {
            client
                .team_tools(
                    required(org, "org")?,
                    query.as_deref(),
                    locale,
                    tag.as_deref(),
                )
                .await
        }
        Team::Tags { command } => tags(command.as_ref(), client, required(org, "org")?).await,
        Team::Status {
            id,
            target_org: None,
        } => client.tool(id, org, "zh").await,
        Team::Status {
            id,
            target_org: Some(target),
        } => {
            let options = client.tool_team_options(id, org).await?;
            let teams = options["teams"]
                .as_array()
                .ok_or_else(|| Error::new("INVALID_RESPONSE", "Missing team options"))?;
            let target = target.to_string();
            teams
                .iter()
                .find(|item| item["id"] == target)
                .cloned()
                .ok_or_else(|| {
                    Error::new(
                        "TEAM_NOT_AVAILABLE",
                        "Target team is absent from tool team available",
                    )
                })
        }
        Team::Retry { id, target_org } => client
            .retry_tool_team_moderation(id, org, *target_org)
            .await
            .map_err(mutation_error),
    }
}

async fn tags(command: Option<&Tags>, client: &Client, org: Uuid) -> Result<Value> {
    match command {
        None | Some(Tags::List) => return Ok(json!(client.tool_labels(org).await?)),
        Some(Tags::Create { name }) => client.create_tool_label(org, name).await,
        Some(Tags::Rename { label_id, name }) => {
            client.rename_tool_label(org, label_id, name).await
        }
        Some(Tags::Delete { label_id }) => client.delete_tool_label(org, label_id).await,
        Some(Tags::Set { id, tag, .. }) => {
            let state = client.tool_labels(org).await?;
            let base = state
                .assignments
                .get(id)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let ids = tag
                .iter()
                .map(|name| state.resolve(name).map(str::to_owned))
                .collect::<Result<Vec<_>>>()?;
            client.assign_tool_labels(org, id, &ids, base).await
        }
    }
    .map_err(mutation_error)
}

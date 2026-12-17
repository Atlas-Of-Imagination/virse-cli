use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    process::Output,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::process::Command;

const ORG: &str = "00000000-0000-0000-0000-000000000001";
const TARGET: &str = "00000000-0000-0000-0000-000000000002";
const OTHER: &str = "00000000-0000-0000-0000-000000000003";
const TOKEN: &str = "virse_sk_tool_sharing";
const LINK: &str = "https://preview.virse.ai/workspace/tools?toolShare=-A_bCd123";

#[derive(Default)]
struct Backend {
    requests: Vec<(String, Value)>,
    responses: VecDeque<(StatusCode, Value)>,
}

type Shared = Arc<Mutex<Backend>>;

async fn handle(
    State(state): State<Shared>,
    Path(path): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let mut state = state.lock().unwrap();
    state.requests.push((path, body));
    assert_eq!(headers["authorization"], format!("Bearer {TOKEN}"));
    assert_eq!(headers["x-virse-client"], "cli");
    assert!(!headers.contains_key("idempotency-key"));
    let (status, value) = state.responses.pop_front().expect("unexpected request");
    if value.is_null() {
        return (status, "truncated").into_response();
    }
    (status, Json(value)).into_response()
}

struct Mock {
    root: tempfile::TempDir,
    base: String,
    state: Shared,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Mock {
    async fn new() -> Self {
        let state = Shared::default();
        let app = Router::new()
            .route("/client-compatibility", get(|| async {
                Json(json!({"minimum_contract_version":1,"require_web_version":false,"policy_id":"test-1"}))
            }))
            .route("/skills/{*path}", post(handle))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            root: tempfile::tempdir().unwrap(),
            base,
            state,
            server,
        }
    }

    fn reply(&self, status: StatusCode, value: Value) {
        self.state
            .lock()
            .unwrap()
            .responses
            .push_back((status, value));
    }

    async fn run(&self, args: &[&str], expected: &[(&str, Value)]) -> Output {
        let output = tokio::time::timeout(
            Duration::from_secs(15),
            Command::new(env!("CARGO_BIN_EXE_virse"))
                .args(["--json", "--org", ORG, "tool"])
                .args(args)
                .env("VIRSE_CONFIG_DIR", self.root.path())
                .env("VIRSE_BACKEND_URL", &self.base)
                .env("VIRSE_API_TOKEN", TOKEN)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        let mut state = self.state.lock().unwrap();
        let expected: Vec<_> = expected
            .iter()
            .map(|(path, body)| {
                let mut body = body.clone();
                body["organizationId"] = json!(ORG);
                (path.to_string(), body)
            })
            .collect();
        assert_eq!(
            state.requests,
            expected,
            "{args:?} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(state.responses.is_empty());
        state.requests.clear();
        output
    }

    async fn ok(&self, args: &[&str], steps: &[(&str, Value, Value)]) -> Value {
        let mut expected = Vec::new();
        for (path, body, reply) in steps {
            self.reply(StatusCode::OK, reply.clone());
            expected.push((*path, body.clone()));
        }
        let output = self.run(args, &expected).await;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

#[tokio::test]
async fn clone_link_lifecycle_and_claim_keep_grants_and_authorization() {
    let mock = Mock::new().await;
    let skill = json!({"skillId":"original"});
    let copy = json!({"skill":{"id":"copy","forkedFromSkillId":"original","isOwner":true}});
    assert_eq!(
        mock.ok(
            &["clone", "original"],
            &[("fork", skill.clone(), copy.clone())]
        )
        .await,
        copy
    );
    let mut state = json!({"skillId":"original","token":"-A_bCd123","enabled":true,"grantCount":4,
        "teamShareScope":"selected","allowedTeamIds":[TARGET]});
    let created = mock
        .ok(
            &[
                "share",
                "create",
                "original",
                "--web-origin",
                "https://preview.virse.ai",
            ],
            &[(
                "share/toggle",
                json!({"skillId":"original","enabled":true}),
                state.clone(),
            )],
        )
        .await;
    assert_eq!(created["linkUrl"], LINK);
    assert_eq!(created["allowedTeamIds"], json!([TARGET]));
    for input in [
        LINK,
        "-A_bCd123",
        "/workspace/tools?lang=en&toolShare=-A_bCd123#view",
    ] {
        let result = mock
            .ok(
                &["share", "claim", input],
                &[(
                    "share/resolve",
                    json!({"token":"-A_bCd123"}),
                    json!({"skill":{"id":"original"}}),
                )],
            )
            .await;
        assert_eq!(result["skill"]["id"], "original");
    }
    state["enabled"] = json!(false);
    let disabled = mock
        .ok(
            &["share", "revoke", "original"],
            &[(
                "share/toggle",
                json!({"skillId":"original","enabled":false}),
                state.clone(),
            )],
        )
        .await;
    assert_eq!(disabled, state);
    assert_eq!(
        mock.ok(
            &["share", "policy", "original"],
            &[("share/link", skill, state.clone())]
        )
        .await,
        state
    );
}

#[tokio::test]
async fn selected_policy_preserves_disabled_link_and_rejects_incomplete_state() {
    let mock = Mock::new().await;
    let teams = json!({"teams":[{"id":TARGET,"name":"Design"}]});
    assert_eq!(
        mock.ok(
            &["share", "search", "--query", "Design"],
            &[(
                "share/teams/search",
                json!({"query":"Design"}),
                teams.clone()
            )]
        )
        .await,
        teams
    );
    let change =
        json!({"skillId":"item","teamShareScope":"selected","allowedTeamIds":[TARGET,OTHER]});
    let after = json!({"skillId":"item","enabled":false,"teamShareScope":"selected","allowedTeamIds":[TARGET,OTHER]});
    let args = [
        "share", "policy", "item", "--scope", "selected", "--team", TARGET, "--team", OTHER,
    ];
    assert_eq!(
        mock.ok(&args, &[("share/toggle", change.clone(), after.clone())])
            .await,
        after
    );
    mock.reply(StatusCode::OK, json!({"skillId":"item"}));
    assert!(
        !mock
            .run(&args, &[("share/toggle", change)])
            .await
            .status
            .success()
    );
    for bad in [
        vec!["share", "policy", "item", "--scope", "selected"],
        vec![
            "share", "policy", "item", "--scope", "all", "--team", TARGET,
        ],
        vec![
            "share",
            "create",
            "item",
            "--web-origin",
            "https://user@wrong.example/",
        ],
        vec![
            "share",
            "claim",
            "/workspace/tools?toolShare=abcd1234&toolShare=efgh5678",
        ],
        vec![
            "share",
            "claim",
            "https://example.org/canvas?toolShare=abcd1234",
        ],
        vec!["team", "tags", "set", "item"],
        vec!["team", "share", "item", "--tag", "  "],
    ] {
        assert!(!mock.run(&bad, &[]).await.status.success());
    }
}

#[tokio::test]
async fn home_publication_and_target_reference_have_separate_actions() {
    let mock = Mock::new().await;
    let skill = json!({"skillId":"item"});
    let target = json!({"skillId":"item","targetOrgId":TARGET});
    let home = mock
        .ok(
            &["team", "share", "item", "--target-org", TARGET],
            &[(
                "share/team",
                target.clone(),
                json!({"shareKind":"home","visibleToTeam":true}),
            )],
        )
        .await;
    assert_eq!(home["withdrawal"]["organizationId"], TARGET);
    let option = json!({"id":TARGET,"alreadyShared":true,"moderationStatus":"rejected","moderationReason":"new version"});
    let options = json!({"teams":[{"id":OTHER},option],"defaultLabels":["photo"]});
    assert_eq!(
        mock.ok(
            &["team", "available", "item"],
            &[("share/team/options", skill.clone(), options.clone())]
        )
        .await,
        options
    );
    assert_eq!(
        mock.ok(
            &["team", "status", "item", "--target-org", TARGET],
            &[("share/team/options", skill.clone(), options)]
        )
        .await,
        option
    );
    let home = json!({"skill":{"id":"item","teamModerationStatus":"timeout","visibleToTeam":true}});
    assert_eq!(
        mock.ok(
            &["team", "status", "item"],
            &[(
                "store/detail",
                json!({"skillId":"item","locale":"zh"}),
                home.clone()
            )]
        )
        .await,
        home
    );
    assert_eq!(
        mock.ok(
            &["team", "share", "item", "--tag", "新品"],
            &[(
                "creator/update",
                json!({"skillId":"item","accessScope":"team","teamLabelNames":["新品"]}),
                home.clone()
            )]
        )
        .await,
        home
    );
    let result = json!({"moderationStatus":"rejected","visibleToTeam":true,"shared":false});
    assert_eq!(
        mock.ok(
            &[
                "team",
                "share",
                "item",
                "--target-org",
                TARGET,
                "--tag",
                "广告",
                "--tag",
                "新  品"
            ],
            &[(
                "share/team",
                json!({"skillId":"item","targetOrgId":TARGET,"labelNames":["广告","新 品"]}),
                result.clone()
            )]
        )
        .await,
        result
    );
    mock.ok(
        &["team", "share", "item", "--target-org", TARGET],
        &[("share/team", target.clone(), result.clone())],
    )
    .await;
    mock.ok(
        &["team", "retry", "item"],
        &[("team/moderation/retry", skill, result.clone())],
    )
    .await;
    mock.ok(
        &["team", "retry", "item", "--target-org", TARGET],
        &[("team/moderation/retry", target.clone(), result)],
    )
    .await;
    let revoked = json!({"skillId":"item","targetOrgId":TARGET,"revoked":true});
    assert_eq!(
        mock.ok(
            &["team", "unshare", "item", "--target-org", TARGET],
            &[("share/team/revoke", target, revoked.clone())]
        )
        .await,
        revoked
    );
    mock.ok(
        &["team", "unshare", "item"],
        &[(
            "creator/update",
            json!({"skillId":"item","accessScope":"personal"}),
            json!({"skill":{"accessScope":"personal"}}),
        )],
    )
    .await;
}

#[tokio::test]
async fn team_filter_and_tag_edits_use_workspace_assignments_not_store_metadata() {
    let mock = Mock::new().await;
    let state = json!({"labels":[{"id":"a","name":"Art"},{"id":"b","name":"Other"}],"assignments":{"match":["a"],"wrong":["b"]}});
    let tools = json!({"skills":[{"id":"wrong","tags":["Art"]},{"id":"match","tags":[]}]});
    for tag in ["art", "a"] {
        let list = mock
            .ok(
                &[
                    "team", "list", "--tag", tag, "--query", "poster", "--locale", "en",
                ],
                &[
                    (
                        "store/list",
                        json!({"categoryId":"custom","query":"poster","locale":"en"}),
                        tools.clone(),
                    ),
                    ("labels/state", json!({}), state.clone()),
                ],
            )
            .await;
        assert_eq!(list["skills"], json!([{"id":"match","tags":[]}]));
    }
    assert_eq!(
        mock.ok(
            &["team", "tags", "list"],
            &[("labels/state", json!({}), state.clone())]
        )
        .await,
        state
    );
    let label = json!({"label":{"id":"c","name":"New"}});
    mock.ok(
        &["team", "tags", "create", "New"],
        &[("labels/create", json!({"name":"New"}), label)],
    )
    .await;
    mock.ok(
        &["team", "tags", "rename", "c", "Next"],
        &[(
            "labels/rename",
            json!({"labelId":"c","name":"Next"}),
            json!({"label":{"id":"c","name":"Next"}}),
        )],
    )
    .await;
    mock.ok(
        &["team", "tags", "delete", "c"],
        &[("labels/delete", json!({"labelId":"c"}), state.clone())],
    )
    .await;
    let assigned = json!({"skillId":"match","labelIds":["b","concurrent"]});
    assert_eq!(
        mock.ok(
            &["team", "tags", "set", "match", "--tag", "Other"],
            &[
                ("labels/state", json!({}), state.clone()),
                (
                    "labels/assign",
                    json!({"skillId":"match","labelIds":["b"],"baseLabelIds":["a"]}),
                    assigned.clone()
                )
            ]
        )
        .await,
        assigned
    );
    mock.ok(
        &["team", "tags", "set", "match", "--clear"],
        &[
            ("labels/state", json!({}), state),
            (
                "labels/assign",
                json!({"skillId":"match","labelIds":[],"baseLabelIds":["a"]}),
                json!({"skillId":"match","labelIds":[]}),
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn writes_are_single_attempt_and_surface_permissions_and_uncertain_outcomes() {
    let mock = Mock::new().await;
    for (status, body) in [
        (StatusCode::OK, Value::Null),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"code":"SYSTEM_ERROR"}),
        ),
    ] {
        mock.reply(status, body);
        let out = mock
            .run(&["clone", "item"], &[("fork", json!({"skillId":"item"}))])
            .await;
        assert_eq!(out.status.code(), Some(7));
        assert!(String::from_utf8_lossy(&out.stderr).contains("TOOL_MUTATION_UNCERTAIN"));
    }
    mock.reply(
        StatusCode::FORBIDDEN,
        json!({"code":"TEAM_SHARE_NOT_AUTHORIZED","message":"permission denied"}),
    );
    let out = mock
        .run(
            &["team", "unshare", "item", "--target-org", TARGET],
            &[(
                "share/team/revoke",
                json!({"skillId":"item","targetOrgId":TARGET}),
            )],
        )
        .await;
    assert_eq!(out.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&out.stderr).contains("TEAM_SHARE_NOT_AUTHORIZED"));
}

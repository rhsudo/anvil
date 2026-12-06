//! Anvil's MCP server at `/mcp` (goals/new-issue), for the agent CLIs Anvil starts. Streamable HTTP, stateless. A
//! call needs Anvil's MCP token (`cli_dirs`), and names its terminal session in `X-Anvil-Session`; both reach the CLI
//! through the session's environment, expanded in the MCP entry Anvil wrote into its own CLI directory.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::ErrorData as McpError;
use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use serde_json::json;

use crate::actors::AppError;
use crate::forgejo::host::Secret;
use crate::local::goals::Goals;
use crate::local::issues::{Answer, Issues};
use crate::local::terminals::Terminals;
use crate::proto::anvil::v1::Decision;

pub const SESSION_HEADER: &str = "x-anvil-session";

#[derive(Clone)]
pub struct Mcp {
    issues: Issues,
    goals: Goals,
    terminals: Terminals,
}

/// The `/mcp` service, to mount behind `guard`.
pub fn service(
    issues: Issues,
    goals: Goals,
    terminals: Terminals,
) -> StreamableHttpService<Mcp, LocalSessionManager> {
    let mcp = Mcp {
        issues,
        goals,
        terminals,
    };
    StreamableHttpService::new(
        move || Ok(mcp.clone()),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            // `loopback_only` already limits Host for the whole app.
            .disable_allowed_hosts(),
    )
}

/// Refuses a call without Anvil's MCP token (401) or from a web page on another origin (403). A CLI sends no Origin.
pub async fn guard(State(token): State<Secret>, request: Request<Body>, next: Next) -> Response {
    let headers = request.headers();
    let text = |name| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    };
    let bearer = text(header::AUTHORIZATION)
        .strip_prefix("Bearer ")
        .unwrap_or_default();
    if !same(bearer.as_bytes(), token.0.as_bytes()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let host = text(header::HOST);
        if origin.to_str().ok() != Some(&format!("http://{host}")) {
            return (StatusCode::FORBIDDEN, "Wrong origin").into_response();
        }
    }
    next.run(request).await
}

/// `POST /hook/stop` (behind `guard`): the Stop hook of Claude Code (an `http` hook) and of pi (Anvil's
/// `anvil-stop.ts`). The body is Claude Code's hook input; the session is `X-Anvil-Session`. A running group
/// session with open steps is sent back to work once; a second stop in a row, or any other session, passes.
pub async fn stop_hook(
    goals: Goals,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> axum::Json<serde_json::Value> {
    let session = headers
        .get("x-anvil-session")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let again = serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v["stop_hook_active"].as_bool())
        .unwrap_or(false);
    // Not a running group session: nothing to keep it at.
    let open: Vec<String> = match goals.group_status(session).await {
        Ok(status) => status["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["done"] != true)
            .filter_map(|s| s["id"].as_str().map(str::to_owned))
            .collect(),
        Err(_) => vec![],
    };
    axum::Json(stop_decision(again, &open))
}

/// The Stop hook's answer: block (with what to do) while steps are open, unless this stop follows a block.
fn stop_decision(again: bool, open: &[String]) -> serde_json::Value {
    if again || open.is_empty() {
        return json!({});
    }
    json!({
        "decision": "block",
        "reason": format!(
            "Steps {} are still open. Work the next one and call complete_step with its id. If it is a manual \
             step, call group_status: the reader ticks it. If you are waiting for the reader, say what you need \
             and stop.",
            open.join(", ")
        ),
    })
}

/// Compares in time that does not depend on where the inputs differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn propose_issue() -> Tool {
    let schema = json!({
        "type": "object",
        "properties": {
            "title": { "type": "string", "description": "A short title for the issue." },
            "body": { "type": "string", "description": "The issue in markdown: the problem, what should change, what is out of scope, how to tell it is done." }
        },
        "required": ["title", "body"]
    });
    let serde_json::Value::Object(schema) = schema else {
        unreachable!()
    };
    Tool::new(
        "propose_issue",
        "Show the reader the issue you converged on. Waits for their decision and returns it: approved, approved \
         with feedback, denied with feedback (revise and propose again), or cancelled. Saving and filing are the \
         reader's, in Anvil.",
        schema,
    )
}

fn tool(name: &str, description: &str, schema: serde_json::Value) -> Tool {
    let serde_json::Value::Object(schema) = schema else {
        unreachable!()
    };
    Tool::new(name.to_owned(), description.to_owned(), schema)
}

/// The goal setup tools (goals/group-sessions), for setup sessions only.
fn setup_tools() -> Vec<Tool> {
    let option = json!({ "type": "object", "properties": { "id": { "type": "string" }, "label": { "type": "string" } },
                         "required": ["id", "label"] });
    vec![
        tool(
            "propose_interview",
            "Ask the reader the questions the issue leaves open, each with options and your recommended answer.              Waits for their answers and returns them, notes included.",
            json!({
                "type": "object",
                "properties": { "questions": { "type": "array", "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "prompt": { "type": "string", "description": "The question." },
                        "description": { "type": "string", "description": "Context the reader needs to answer." },
                        "options": { "type": "array", "items": option },
                        "recommended": { "type": "array", "items": { "type": "string" }, "description": "The ids of the options you recommend." },
                        "multiple": { "type": "boolean", "description": "More than one option may be chosen." }
                    },
                    "required": ["id", "prompt", "options", "recommended"]
                } } },
                "required": ["questions"]
            }),
        ),
        tool(
            "propose_facts",
            "Propose the goal's facts: what is true when it is done, one per fact, each marked whether a command can              check it. Waits for the reader to accept, edit or remove them; returns the accepted facts, or comments              to revise.",
            json!({
                "type": "object",
                "properties": { "facts": { "type": "array", "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "1, 2, 3…; keep an old fact's id when continuing a goal." },
                        "text": { "type": "string" },
                        "automated": { "type": "boolean", "description": "A command can check it." }
                    },
                    "required": ["id", "text", "automated"]
                } } },
                "required": ["facts"]
            }),
        ),
        tool(
            "propose_plan",
            "Propose plan.md, written from the goal-setup skill's template. Anvil checks it first and refuses it at              once with every issue and its line; a valid plan waits for the reader's decision: approved, approved              with feedback, or denied with feedback (revise and propose again).",
            json!({
                "type": "object",
                "properties": { "markdown": { "type": "string", "description": "The whole plan.md." } },
                "required": ["markdown"]
            }),
        ),
    ]
}

/// The group session tools (goals/group-sessions), for group sessions only.
fn group_tools() -> Vec<Tool> {
    let none = json!({ "type": "object", "properties": {} });
    vec![
        tool(
            "group_status",
            "This group's steps (id, text, verify command, done, the last verify output) and the next open step.",
            none,
        ),
        tool(
            "complete_step",
            "Complete the next open step: Anvil runs its verify command in this worktree (up to 10 minutes) and ticks \
             the step only when it exits 0. A failing verify returns its output: fix the cause and call again. Only \
             the next step is accepted; a manual step is ticked by the reader.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string", "description": "The step id, N.M." } },
                "required": ["id"]
            }),
        ),
        tool(
            "record_deviation",
            "Record where the work departs from the plan, and why. Kept with the goal and shown to later groups.",
            json!({
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"]
            }),
        ),
        tool(
            "finish_group",
            "Once every step passes: leave short notes for the pull request (what changed, anything the reviewer \
             should know), then stop. The reader closes the session.",
            json!({
                "type": "object",
                "properties": { "notes": { "type": "string" } },
                "required": ["notes"]
            }),
        ),
    ]
}

fn text(s: impl Into<String>) -> Result<CallToolResponse, McpError> {
    Ok(CallToolResult::success(vec![ContentBlock::text(s.into())]).into())
}

/// The tool's answer to the agent, in the words the skill expects.
pub fn reply(answer: &Answer) -> String {
    match answer {
        Answer::Decided {
            decision, feedback, ..
        } => match *decision {
            Decision::DECISION_APPROVE => {
                "approved: the reader approved the issue. Stop here; Anvil saves or files it."
                    .into()
            }
            Decision::DECISION_APPROVE_WITH_FEEDBACK => format!(
                "approved with feedback: the reader approved the issue; their feedback is kept with it. Stop here; \
                 do not propose again.\n\n# Feedback\n\n{feedback}"
            ),
            _ => format!(
                "denied: the reader denied this proposal. Revise the issue with their feedback, asking a follow-up \
                 question first if it is unclear, then call propose_issue again.\n\n# Feedback\n\n{feedback}"
            ),
        },
        Answer::Cancelled => {
            "cancelled: the proposal was withdrawn without a decision. Stop here.".into()
        }
    }
}

impl ServerHandler for Mcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let mut tools = vec![propose_issue()];
        tools.extend(setup_tools());
        tools.extend(group_tools());
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let session = context
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|p| session_of(&p.headers))
            .unwrap_or_default();
        let name = request.name.to_string();
        if matches!(
            name.as_str(),
            "group_status" | "complete_step" | "record_deviation" | "finish_group"
        ) {
            return self.call_group_tool(&name, request, session).await;
        }
        if name != "propose_issue" {
            return self.call_setup_tool(&name, request, context, session).await;
        }
        let Some((kind, cwd)) = self
            .terminals
            .purpose_session(&session, crate::local::terminals::ISSUE)
            .await
        else {
            return Err(McpError::invalid_request(
                "propose_issue works only in a running New issue session started by Anvil.",
                None,
            ));
        };
        let args = request.arguments.unwrap_or_default();
        let field = |k: &str| {
            args.get(k)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned()
        };
        let proposal = self
            .issues
            .propose(
                &session,
                kind.as_str(),
                &cwd,
                &field("title"),
                &field("body"),
            )
            .await
            .map_err(|e| McpError::invalid_params(format!("{e:?}"), None))?;
        let answer = self
            .wait(&session, self.issues.put(proposal), &context)
            .await;
        text(reply(&answer))
    }
}

impl Mcp {
    /// Waits for the reader's answer; the call dropping or the session ending withdraws the proposal.
    async fn wait(
        &self,
        session: &str,
        answer: impl Future<Output = Answer>,
        context: &RequestContext<RoleServer>,
    ) -> Answer {
        let mut every = tokio::time::interval(Duration::from_secs(2));
        tokio::pin!(answer);
        loop {
            tokio::select! {
                a = &mut answer => break a,
                () = context.ct.cancelled() => break self.withdraw(session).await,
                _ = every.tick() => if !self.terminals.running(session).await {
                    break self.withdraw(session).await;
                }
            }
        }
    }

    /// Withdraws the session's proposal: the agent hears `Cancelled`.
    async fn withdraw(&self, session: &str) -> Answer {
        self.issues.withdraw(session).await;
        Answer::Cancelled
    }

    async fn call_setup_tool(
        &self,
        name: &str,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
        session: String,
    ) -> Result<CallToolResponse, McpError> {
        let kind = match name {
            "propose_interview" => "interview",
            "propose_facts" => "facts",
            "propose_plan" => "plan",
            _ => {
                return Err(McpError::invalid_params(
                    format!("No tool named {name}"),
                    None,
                ));
            }
        };
        if self
            .terminals
            .purpose_session(&session, crate::local::terminals::SETUP)
            .await
            .is_none()
        {
            return Err(McpError::invalid_request(
                format!("{name} works only in a running goal setup session started by Anvil."),
                None,
            ));
        }
        let args = serde_json::Value::Object(request.arguments.unwrap_or_default());
        let proposed = match kind {
            "interview" => {
                self.goals
                    .propose_interview(&session, &args["questions"])
                    .await
            }
            "facts" => self.goals.propose_facts(&session, &args["facts"]).await,
            _ => {
                let md = args["markdown"].as_str().unwrap_or_default();
                self.goals.propose_plan(&session, md).await
            }
        };
        let proposal = match proposed {
            Ok(p) => p,
            // What the agent must fix (a refused plan, a missing field) is its tool result, not a protocol error.
            Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
                return Ok(CallToolResult::error(vec![ContentBlock::text(m)]).into());
            }
            Err(e) => return Err(McpError::internal_error(format!("{e:?}"), None)),
        };
        let answer = self
            .wait(&session, self.goals.put(proposal), &context)
            .await;
        text(crate::local::goals::reply(kind, &answer))
    }
}

impl Mcp {
    /// The group tools answer at once (a verify waits for its command): nothing waits on the reader.
    async fn call_group_tool(
        &self,
        name: &str,
        request: CallToolRequestParams,
        session: String,
    ) -> Result<CallToolResponse, McpError> {
        if self
            .terminals
            .purpose_session(&session, crate::local::terminals::GROUP)
            .await
            .is_none()
        {
            return Err(McpError::invalid_request(
                format!("{name} works only in a running group session started by Anvil."),
                None,
            ));
        }
        let args = serde_json::Value::Object(request.arguments.unwrap_or_default());
        let field = |k: &str| args[k].as_str().unwrap_or_default().to_owned();
        let done = match name {
            "group_status" => self
                .goals
                .group_status(&session)
                .await
                .map(|v| v.to_string()),
            "complete_step" => match self.goals.complete_step(&session, &field("id")).await {
                Ok((true, output)) => Ok(format!(
                    "passed: step {} is ticked.\n\n{output}",
                    field("id")
                )),
                Ok((false, output)) => {
                    let failed = format!(
                        "failed: the verify command for step {} did not pass. Fix the cause and call \
                         complete_step again.\n\n{output}",
                        field("id")
                    );
                    return Ok(CallToolResult::error(vec![ContentBlock::text(failed)]).into());
                }
                Err(e) => Err(e),
            },
            "record_deviation" => self
                .goals
                .record_deviation(&session, &field("text"))
                .await
                .map(|()| "recorded.".to_owned()),
            _ => self
                .goals
                .finish_group(&session, &field("notes"))
                .await
                .map(|()| "finished: stop here. The reader closes the session.".to_owned()),
        };
        match done {
            Ok(t) => text(t),
            // What the agent must fix (the wrong step, a missing field) is its tool result, not a protocol error.
            Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
                Ok(CallToolResult::error(vec![ContentBlock::text(m)]).into())
            }
            Err(e) => Err(McpError::internal_error(format!("{e:?}"), None)),
        }
    }
}

fn session_of(headers: &HeaderMap) -> Option<String> {
    headers
        .get(SESSION_HEADER)?
        .to_str()
        .ok()
        .map(str::to_owned)
}

#[cfg(test)]
mod stop_tests {
    use super::stop_decision;

    #[test]
    fn blocks_once_while_steps_are_open() {
        let open = vec!["1.2".to_owned()];
        assert_eq!(stop_decision(false, &open)["decision"], "block");
        assert!(
            stop_decision(false, &open)["reason"]
                .as_str()
                .unwrap()
                .contains("1.2")
        );
        assert_eq!(stop_decision(true, &open), serde_json::json!({}));
        assert_eq!(stop_decision(false, &[]), serde_json::json!({}));
    }
}

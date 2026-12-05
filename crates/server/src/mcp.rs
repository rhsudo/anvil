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

use crate::host::Secret;
use crate::issues::{Answer, Issues};
use crate::proto::anvil::v1::Decision;
use crate::terminals::Terminals;

pub const SESSION_HEADER: &str = "x-anvil-session";

#[derive(Clone)]
pub struct Mcp {
    issues: Issues,
    terminals: Terminals,
}

/// The `/mcp` service, to mount behind `guard`.
pub fn service(
    issues: Issues,
    terminals: Terminals,
) -> StreamableHttpService<Mcp, LocalSessionManager> {
    let mcp = Mcp { issues, terminals };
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

fn text(s: impl Into<String>) -> Result<CallToolResponse, McpError> {
    Ok(CallToolResult::success(vec![ContentBlock::text(s.into())]).into())
}

/// The tool's answer to the agent, in the words the skill expects.
pub fn reply(answer: &Answer) -> String {
    match answer {
        Answer::Decided { decision, feedback } => match *decision {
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
        Ok(ListToolsResult::with_all_items(vec![propose_issue()]))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        if request.name != "propose_issue" {
            return Err(McpError::invalid_params(
                format!("No tool named {}", request.name),
                None,
            ));
        }
        let session = context
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|p| session_of(&p.headers))
            .unwrap_or_default();
        let Some((kind, cwd)) = self.terminals.issue_session(&session).await else {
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
        let mut answer = self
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
        let mut every = tokio::time::interval(Duration::from_secs(2));
        let answer = loop {
            tokio::select! {
                a = &mut answer => break a.unwrap_or(Answer::Cancelled),
                () = context.ct.cancelled() => {
                    self.issues.cancel(&session);
                    break Answer::Cancelled;
                }
                _ = every.tick() => if !self.terminals.running(&session) {
                    self.issues.cancel(&session);
                    break Answer::Cancelled;
                }
            }
        };
        text(reply(&answer))
    }
}

fn session_of(headers: &HeaderMap) -> Option<String> {
    headers
        .get(SESSION_HEADER)?
        .to_str()
        .ok()
        .map(str::to_owned)
}

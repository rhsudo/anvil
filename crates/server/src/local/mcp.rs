//! Anvil's MCP server and Stop hook (goals/new-issue, goals/tauri group 5), for the agent CLIs Anvil starts. Both
//! answer on a Unix socket beside the database (`socket_path`, mode 0600), which the CLIs reach through `anvil mcp`
//! and `anvil hook stop` (`relay`). Each connection opens with one line, a `Hello` naming its kind, Anvil's MCP token
//! (`cli_dirs`) and its terminal session; both reach the CLI through the session's environment.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rmcp::ErrorData as McpError;
use rmcp::ServerHandler;
use rmcp::ServiceExt;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{RequestContext, RoleServer};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::actors::AppError;
use crate::ai::review::AiReviews;
use crate::forgejo::host::Secret;
use crate::local::goals::Goals;
use crate::local::issues::{Answer, Issues};
use crate::local::ledger::Actor;
use crate::local::terminals::Terminals;
use crate::otp::Handle;
use crate::proto::anvil::v1::Decision;
use crate::review::pr::{GetChecks, GetJobLog, PrActor};
use anvil_core::local::issue::Evidence;

#[derive(Clone)]
pub struct Mcp {
    issues: Issues,
    goals: Goals,
    terminals: Terminals,
    /// The PR page's checks and job logs, read for the CI tools with the reader's token (never shown to the agent).
    pr: Handle<PrActor>,
    /// The AI reviews, read (never started or stopped) for the review tools.
    ai: AiReviews,
    /// The terminal session this connection named in its hello.
    session: String,
}

/// The hello's limits: it comes before the token is checked.
const HELLO_MAX: u64 = 64 * 1024;
const HELLO_WAIT: Duration = Duration::from_secs(10);

/// The first line of every connection (`relay` writes it).
#[derive(Serialize, Deserialize)]
pub struct Hello {
    /// `mcp`: the rest of the connection is an MCP session. `stop`: `input` is the Stop hook's input.
    pub kind: String,
    pub token: String,
    pub session: String,
    #[serde(default)]
    pub input: serde_json::Value,
}

/// The socket: beside the database, so a test or demo database gets its own, and a session that outlives an Anvil
/// restart finds the new one at the same path.
pub fn socket_path(db: &Path) -> PathBuf {
    db.parent().unwrap_or(Path::new(".")).join("anvil.sock")
}

/// Serves the MCP server and the Stop hook on `path` for as long as Anvil runs. A file left there by an Anvil that
/// stopped is replaced; the lock on the database means no other Anvil is using it.
pub fn serve(
    path: &Path,
    issues: Issues,
    goals: Goals,
    terminals: Terminals,
    pr: Handle<PrActor>,
    ai: AiReviews,
) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    // Only the reader's own processes: the token is the second lock.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let token = terminals.cli().token().clone();
    let mcp = Mcp {
        issues,
        goals,
        terminals,
        pr,
        ai,
        session: String::new(),
    };
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    tokio::spawn(connection(stream, mcp.clone(), token.clone()));
                }
                // Out of file descriptors, say: keep serving once some are free, as axum's `serve` does.
                Err(e) => {
                    eprintln!("anvil: the agents' socket could not accept a connection: {e}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    });
    Ok(())
}

/// One connection: the hello, then an MCP session or one Stop hook answer. A connection that fails just ends: its
/// relay tells the CLI.
async fn connection(stream: UnixStream, mut mcp: Mcp, token: Secret) {
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    let mut line = String::new();
    // Before the token is checked: a bounded line, soon.
    let mut bounded = (&mut read).take(HELLO_MAX);
    let hello = bounded.read_line(&mut line);
    if !matches!(tokio::time::timeout(HELLO_WAIT, hello).await, Ok(Ok(n)) if n > 0) {
        return;
    }
    let reply = |v: serde_json::Value| format!("{v}\n");
    let hello = match serde_json::from_str::<Hello>(&line) {
        Ok(h) if same(h.token.as_bytes(), token.0.as_bytes()) => h,
        Ok(_) => {
            let refused = json!({ "error": "Anvil refused the call: wrong or missing MCP token" });
            return write
                .write_all(reply(refused).as_bytes())
                .await
                .unwrap_or_default();
        }
        Err(_) => {
            let refused = json!({ "error": "Anvil refused the call: not a hello" });
            return write
                .write_all(reply(refused).as_bytes())
                .await
                .unwrap_or_default();
        }
    };
    match hello.kind.as_str() {
        "stop" => {
            let answer = stop(&mcp.goals, &hello.session, &hello.input).await;
            write
                .write_all(reply(answer).as_bytes())
                .await
                .unwrap_or_default();
        }
        "plan" => {
            let answer = plan(&mcp, &hello.session, &hello.input, &mut read).await;
            write
                .write_all(reply(answer).as_bytes())
                .await
                .unwrap_or_default();
        }
        "mcp" => {
            if write.write_all(reply(json!({})).as_bytes()).await.is_err() {
                return;
            }
            mcp.session = hello.session;
            // Serves until the relay closes.
            match mcp.serve((read, write)).await {
                Ok(running) => {
                    if let Err(e) = running.waiting().await {
                        eprintln!("anvil: an MCP session failed: {e}");
                    }
                }
                Err(e) => eprintln!("anvil: an MCP session did not start: {e}"),
            }
        }
        _ => {
            let refused = json!({ "error": "Anvil refused the call: unknown kind" });
            write
                .write_all(reply(refused).as_bytes())
                .await
                .unwrap_or_default();
        }
    }
}

/// The Stop hook of Claude Code (`anvil hook stop`) and of pi (Anvil's `anvil-stop.ts`). `input` is Claude Code's
/// hook input. A running group session with open steps is sent back to work once; a second stop in a row, or any
/// other session, passes.
pub async fn stop(goals: &Goals, session: &str, input: &serde_json::Value) -> serde_json::Value {
    let again = input["stop_hook_active"].as_bool().unwrap_or(false);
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
    stop_decision(again, &open)
}

/// The draft gate (goals/workflow-in-app): a group session leaving plan mode (Claude Code's `ExitPlanMode` hook,
/// `anvil hook plan`, or pi's `exit_plan_mode`) waits here for the reader's decision on its plan, put up as the
/// group's draft. `{}` for any other session: no gate. The answer is `{decision: approved | denied, feedback}`; the
/// relay or the extension turns it into its CLI's own words. The hook closing, or the session ending, withdraws it.
pub async fn plan(
    mcp: &Mcp,
    session: &str,
    input: &serde_json::Value,
    read: &mut (impl tokio::io::AsyncRead + Unpin),
) -> serde_json::Value {
    let markdown = input["tool_input"]["plan"].as_str().unwrap_or_default();
    let proposal = match mcp.goals.propose_draft(session, markdown).await {
        Ok(Some(p)) => p,
        Ok(None) => return json!({}),
        Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
            return json!({ "decision": "denied", "feedback": m });
        }
        Err(e) => return json!({ "error": format!("{e:?}") }),
    };
    let answer = mcp.goals.put(proposal);
    tokio::pin!(answer);
    let mut every = tokio::time::interval(Duration::from_secs(2));
    let mut byte = [0u8; 1];
    let answer = loop {
        tokio::select! {
            a = &mut answer => break a,
            // The relay never writes after its hello: anything here is it going away.
            _ = read.read(&mut byte) => break mcp.withdraw(session).await,
            _ = every.tick() => if !mcp.terminals.running(session).await {
                break mcp.withdraw(session).await;
            }
        }
    };
    match answer {
        Answer::Decided {
            decision, feedback, ..
        } => {
            let word = if decision == Decision::DECISION_DENY {
                "denied"
            } else {
                "approved"
            };
            json!({ "decision": word, "feedback": feedback })
        }
        Answer::Cancelled => {
            json!({ "decision": "denied", "feedback": "The plan was withdrawn without a decision." })
        }
    }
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

/// The tools of every agent session (goals/workflow-in-app): issues through Anvil, and CI read for the agent.
fn ledger_tools() -> Vec<Tool> {
    vec![
        tool(
            "issue_create",
            "Record an idea, a bug, a plan correction or a piece of work as an Anvil issue, saved and open. This is \
             the only way to record one: never write it to a file. Anvil notes this session's goal and group. A \
             correction keeps the plan's wording it replaces; the plan's text is never edited.",
            json!({
                "type": "object",
                "properties": {
                    "type": { "type": "string", "enum": ["bug", "idea", "correction", "work"] },
                    "title": { "type": "string" },
                    "body": { "type": "string", "description": "Markdown." },
                    "replaces": { "type": "string", "description": "A correction: the plan's or a fact's wording it replaces (required for a correction)." },
                    "goal": { "type": "string", "description": "A correction to another goal than this session's: its id." }
                },
                "required": ["type", "title", "body"]
            }),
        ),
        tool(
            "issue_comment",
            "Comment on an Anvil issue; kept in its history.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string" }, "body": { "type": "string", "description": "Markdown." } },
                "required": ["id", "body"]
            }),
        ),
        tool(
            "issue_set_state",
            "Move an Anvil issue: open, in_progress, closed or parked. Closing needs evidence (what fixed it, or the \
             pull request's url); parking needs a reason.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "state": { "type": "string", "enum": ["open", "in_progress", "closed", "parked"] },
                    "reason": { "type": "string", "description": "Why it is parked." },
                    "evidence": { "type": "string", "description": "What closed it: a note, or the PR's url." }
                },
                "required": ["id", "state"]
            }),
        ),
        tool(
            "issue_history",
            "An Anvil issue's whole record as markdown: the issue, its type and state, evidence, each proposal and \
             decision, the conversation it came from, and every change and comment with who made it.",
            json!({ "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] }),
        ),
        tool(
            "ci_status",
            "The checks on Forgejo for this session's branch head (pushed), or for a pull request: each job's name, \
             state and job id. Anvil reads them on your behalf.",
            json!({
                "type": "object",
                "properties": { "pr": { "type": "integer", "description": "A pull request number in this repository; leave out for the branch head." } }
            }),
        ),
        tool(
            "job_log",
            "One job's log from ci_status (or one step of it): Anvil's stored log, or read from Forgejo when it isn't \
             stored yet.",
            json!({
                "type": "object",
                "properties": {
                    "job": { "type": "integer", "description": "The job id from ci_status." },
                    "step": { "type": "integer", "description": "One step's number; leave out for every step." },
                    "pr": { "type": "integer", "description": "The pull request ci_status read; leave out for the branch head." }
                },
                "required": ["job"]
            }),
        ),
        tool(
            "review_status",
            "The AI review of a pull request, or of this session's folder (a local review): running, failed, done or \
             none, and the last finished review's head sha, time, model and verdict. Read-only: the reader starts a \
             review on the PR page. Poll it to watch a running review.",
            json!({
                "type": "object",
                "properties": { "pr": { "type": "integer", "description": "A pull request number in this repository; leave out for this folder's local review." } }
            }),
        ),
        tool(
            "review_findings",
            "The AI review's findings as markdown (the PR page's Copy as Markdown), with the head sha it reviewed and \
             whether the head has moved since. While a review runs, what is there so far, marked unfinished.",
            json!({
                "type": "object",
                "properties": { "pr": { "type": "integer", "description": "A pull request number in this repository; leave out for this folder's local review." } }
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
        // The shared tools, plus proposals, setup and groups only for a session Anvil knows has a purpose: an ordinary
        // terminal session, or one it cannot confirm yet, lists only what it could call.
        let purpose = matches!(
            self.terminals.agent_session(&self.session).await,
            Some((purpose, _, _)) if !purpose.is_empty()
        );
        let mut tools = vec![];
        if purpose {
            tools.push(propose_issue());
            tools.extend(setup_tools());
            tools.extend(group_tools());
        }
        tools.extend(ledger_tools());
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let session = self.session.clone();
        let name = request.name.to_string();
        if matches!(
            name.as_str(),
            "group_status" | "complete_step" | "record_deviation" | "finish_group"
        ) {
            return self.call_group_tool(&name, request, session).await;
        }
        if matches!(
            name.as_str(),
            "issue_create"
                | "issue_comment"
                | "issue_set_state"
                | "issue_history"
                | "ci_status"
                | "job_log"
                | "review_status"
                | "review_findings"
        ) {
            let args = serde_json::Value::Object(request.arguments.unwrap_or_default());
            return match self.call_ledger_tool(&name, &args, &session).await {
                Ok(t) => text(t),
                // What the agent must fix is its tool result, not a protocol error.
                Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
                    Ok(CallToolResult::error(vec![ContentBlock::text(m)]).into())
                }
                Err(e) => Err(McpError::internal_error(format!("{e:?}"), None)),
            };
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

impl Mcp {
    /// The issue and CI tools, for any session Anvil started for an agent. Every change is the session's.
    async fn call_ledger_tool(
        &self,
        name: &str,
        args: &serde_json::Value,
        session: &str,
    ) -> Result<String, AppError> {
        let Some((purpose, kind, cwd)) = self.terminals.agent_session(session).await else {
            return Err(AppError::Precondition(format!(
                "{name} works only in a running session started by Anvil."
            )));
        };
        let field = |k: &str| args[k].as_str().unwrap_or_default().trim().to_owned();
        let actor = Actor::Session(session.to_owned());
        match name {
            "issue_create" => {
                if purpose == crate::local::terminals::ISSUE {
                    return Err(AppError::Precondition(
                        "This is a New issue session: propose the issue with propose_issue, for the reader to \
                         approve."
                            .into(),
                    ));
                }
                let new = crate::local::issues::NewIssue {
                    actor,
                    session: session.to_owned(),
                    kind: kind.as_str().to_owned(),
                    cwd,
                    r#type: field("type"),
                    title: field("title"),
                    body: field("body"),
                    goal: field("goal"),
                    replaces: field("replaces"),
                };
                let i = self.issues.create(new).await?;
                Ok(format!("created: issue {} ({}, open).", i.id, i.r#type))
            }
            "issue_comment" => {
                self.issues
                    .comment(actor, &field("id"), &field("body"))
                    .await?;
                Ok("commented.".into())
            }
            "issue_set_state" => {
                let note = field("evidence");
                let evidence = (!note.is_empty()).then(|| {
                    if note.starts_with("http://") || note.starts_with("https://") {
                        Evidence::Pr(note)
                    } else {
                        Evidence::Note(note)
                    }
                });
                let to = field("state");
                let i = self
                    .issues
                    .set_state(actor, &field("id"), &to, &field("reason"), evidence)
                    .await?;
                Ok(format!("{}: issue {}.", i.state, i.id))
            }
            "issue_history" => Ok(self.issues.get(&field("id")).await?.markdown),
            "review_status" | "review_findings" => {
                let (repo, number) = self.review_ref(&cwd, args).await?;
                let (_, rx) = self.ai.watch(&repo, number).await?;
                let state = rx.borrow().clone();
                let status = review_status(&state);
                if name == "review_status" || state.result.as_option().is_none() {
                    return Ok(status);
                }
                let md = self.ai.markdown(&repo, number).await?;
                Ok(format!("{status}\n{md}"))
            }
            "ci_status" => {
                let (repo, number, sha) = self.ci_head(&cwd, args).await?;
                let got = self
                    .pr
                    .send(GetChecks { repo, number, sha })
                    .await
                    .map_err(|e| AppError::Precondition(format!("Anvil's PR server: {e:?}")))??;
                let mut out = format!("head {}: {}\n", got.head_sha, got.summary);
                for c in &got.checks {
                    let job = if c.job_id > 0 {
                        format!(" (job {})", c.job_id)
                    } else {
                        String::new()
                    };
                    out += &format!("- {}: {}{job}\n", c.name, c.label);
                    for st in &c.steps {
                        out += &format!("  - step {} {}: {}\n", st.number, st.name, st.label);
                    }
                }
                Ok(out)
            }
            _ => {
                let (repo, number, sha) = self.ci_head(&cwd, args).await?;
                let job_id = args["job"].as_i64().unwrap_or_default();
                let step = args["step"].as_u64();
                let got = self
                    .pr
                    .send(GetJobLog {
                        repo,
                        number,
                        job_id,
                        attempt: 0,
                        checked: false,
                        skip: vec![],
                        sha,
                    })
                    .await
                    .map_err(|e| AppError::Precondition(format!("Anvil's PR server: {e:?}")))??;
                if !got.refused.is_empty() {
                    return Ok(format!("not stored: {}", got.refused));
                }
                if got.steps.is_empty() {
                    return Ok(got.text);
                }
                let steps = got
                    .steps
                    .iter()
                    .filter(|s| step.is_none_or(|n| u64::from(s.number) == n));
                Ok(steps
                    .map(|s| format!("## step {}\n\n{}\n", s.number, s.text))
                    .collect())
            }
        }
    }

    /// The review the review tools read: `pr` in the folder's Forgejo repository, or the folder's local review.
    async fn review_ref(
        &self,
        cwd: &str,
        args: &serde_json::Value,
    ) -> Result<(String, u64), AppError> {
        if let Some(n) = pr_arg(args)? {
            let repo = self.issues.repo(cwd).await?;
            if repo.is_empty() {
                return Err(AppError::Precondition(
                    "This folder's origin is not on the configured Forgejo: name no pr to read its local review."
                        .into(),
                ));
            }
            return Ok((repo, n));
        }
        let r = crate::proto::anvil::v1::LocalRef {
            path: cwd.to_owned(),
            mode: "all".into(),
            ..Default::default()
        };
        Ok((crate::local::local_ref(&r)?.key(), 0))
    }

    /// The repository, and the PR or commit the CI tools read: `pr`, or the branch head of the session's folder.
    async fn ci_head(
        &self,
        cwd: &str,
        args: &serde_json::Value,
    ) -> Result<(String, u64, String), AppError> {
        let repo = self.issues.repo(cwd).await?;
        if repo.is_empty() {
            return Err(AppError::Precondition(
                "This folder's origin is not on the configured Forgejo: there is no CI to read."
                    .into(),
            ));
        }
        if let Some(n) = pr_arg(args)? {
            return Ok((repo, n, String::new()));
        }
        let head = crate::local::git(cwd, &["rev-parse", "HEAD"]).await?;
        Ok((repo, 0, String::from_utf8_lossy(&head).trim().to_owned()))
    }
}

/// The `pr` a tool names: absent means none; anything but a whole number is refused, so a `"95"` is not taken
/// for no PR and answered about something else.
fn pr_arg(args: &serde_json::Value) -> Result<Option<u64>, AppError> {
    match &args["pr"] {
        serde_json::Value::Null => Ok(None),
        v => v.as_u64().map(Some).ok_or_else(|| {
            AppError::Invalid(format!(
                "pr must be a whole number (a PR's number), not {v}."
            ))
        }),
    }
}

/// The review's state for the agent: the run now, then the last finished review.
fn review_status(s: &crate::proto::anvil::v1::WatchAiReviewResponse) -> String {
    use crate::proto::anvil::v1::watch_ai_review_response::State;
    let mut out = match &s.state {
        Some(State::Running(r)) if r.waiting => format!(
            "running: waiting for the model {}. Unfinished: its findings so far are the last finished review's.\n",
            r.model
        ),
        Some(State::Running(r)) => format!(
            "running: since {} on {}. Unfinished: its findings so far are the last finished review's.\n",
            anvil_core::workbench::ms_iso(r.started_ms),
            r.model
        ),
        Some(State::Failed(f)) => format!("failed: {}\n", f.message),
        None if s.result.as_option().is_some() => "done.\n".into(),
        None => {
            return "none: no AI review yet. The reader starts one on the PR page.\n".into();
        }
    };
    if let Some(r) = s.result.as_option() {
        let head = if r.stale {
            "an older head: the code has moved since"
        } else {
            "the current head"
        };
        out += &format!(
            "last review: head {} ({head}), {} with {} ({}): {}, {} important, {} nit, {} pre-existing.\n",
            r.head_sha,
            anvil_core::workbench::ms_iso(r.written_ms),
            r.model,
            r.prompt,
            r.correctness,
            r.important,
            r.nit,
            r.pre_existing
        );
    }
    out
}

#[cfg(test)]
mod review_tool_tests {
    use super::{pr_arg, review_status};
    use crate::proto::anvil::v1::{WatchAiReviewResponse, watch_ai_review_response as w};
    use serde_json::json;

    #[test]
    fn a_pr_that_is_not_a_whole_number_is_refused_not_ignored() {
        assert_eq!(pr_arg(&json!({})).unwrap(), None);
        assert_eq!(pr_arg(&json!({ "pr": 95 })).unwrap(), Some(95));
        for bad in [json!("95"), json!(95.5), json!(-1), json!(true)] {
            assert!(pr_arg(&json!({ "pr": bad })).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_review_waiting_for_its_model_is_marked_unfinished() {
        let s = WatchAiReviewResponse {
            state: Some(w::State::Running(Box::new(w::Running {
                model: "m".into(),
                waiting: true,
                ..Default::default()
            }))),
            ..Default::default()
        };
        let out = review_status(&s);
        assert!(
            out.starts_with("running: waiting") && out.contains("Unfinished"),
            "{out}"
        );
    }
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

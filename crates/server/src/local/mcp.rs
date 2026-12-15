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
    PaginatedRequestParams, ProgressNotificationParam, ServerCapabilities, ServerConfig, Tool,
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
use crate::local::terminals::{Terminals, same_folder};
use crate::otp::Handle;
use crate::proto::anvil::v1::{Decision, Issue};
use crate::review::pr::{GetChecks, GetJobLog, PrActor};
use anvil_core::local::issue::Evidence;

#[derive(Clone)]
pub struct Mcp {
    issues: Issues,
    /// Checks what an agent asks to write to itsaplan; the key stays in Anvil.
    itsaplan: crate::itsaplan::Itsaplan,
    goals: Goals,
    terminals: Terminals,
    /// The PR page's checks and job logs, read for the CI tools with the reader's token (never shown to the agent).
    pr: Handle<PrActor>,
    /// The AI reviews: read for the review tools; finish_group starts (and Stop ends) a group's review.
    ai: AiReviews,
    /// The repositories' code indexes, for code_search.
    code_index: crate::local::code_index::CodeIndex,
    /// The inbox: threads the reader and the sessions write in.
    inbox: crate::local::inbox::Inbox,
    /// The PR watcher's waiting line, handed to the hooks with the inbox's text.
    notify: crate::local::notify::Notify,
    /// For the reader's Forgejo client: a branch's head, for the CI tools' `ref`.
    pool: sqlx::SqlitePool,
    /// The terminal session this connection named in its hello.
    session: String,
}

/// The hello's limits: it comes before the token is checked.
const HELLO_MAX: u64 = 64 * 1024;
/// How often a tool call that is still working says so. A client drops a call that is silent for long (Claude Code:
/// 30 minutes), and finish_group's tests and review, a long verify or the reader's decision can take longer.
const PROGRESS_EVERY: Duration = Duration::from_secs(30);
const HELLO_WAIT: Duration = Duration::from_secs(10);
/// How an issue tool's `id` may name an issue (`Mcp::resolve_issue`).
const ID_DOC: &str = "Its id, a prefix of it, or its itsaplan key (ANV-12).";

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
pub fn serve(path: &Path, actors: &crate::Actors) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    // Only the reader's own processes: the token is the second lock.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let token = actors.terminals.cli().token().clone();
    let mcp = Mcp {
        issues: actors.issues.clone(),
        itsaplan: crate::itsaplan::Itsaplan::new(actors.pool.clone()),
        goals: actors.goals.clone(),
        terminals: actors.terminals.clone(),
        pr: actors.pr.clone(),
        ai: actors.ai_reviews.clone(),
        code_index: actors.code_index.clone(),
        inbox: actors.inbox.clone(),
        notify: actors.notify.clone(),
        pool: actors.pool.clone(),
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
            let mut said = vec![];
            // The group logic let it stop: a message the inbox gave it goes first.
            let answer = match answer.get("decision") {
                Some(_) => answer,
                None => match hooked(&mcp, &hello.session).await {
                    Ok((text, s)) if !text.is_empty() => {
                        said = s;
                        json!({ "decision": "block", "reason": text })
                    }
                    _ => answer,
                },
            };
            if write.write_all(reply(answer).as_bytes()).await.is_ok() {
                given(&mcp, &hello.session, said);
            }
        }
        // What the inbox gave this session: Claude Code's PostToolUse and Stop hooks (`anvil hook inbox`), pi's
        // extension. `{text}`, empty when nothing waits.
        "inbox" => {
            let (answer, said) = match hooked(&mcp, &hello.session).await {
                Ok((text, said)) => (json!({ "text": text }), said),
                Err(e) => (json!({ "error": format!("{e:?}") }), vec![]),
            };
            if write.write_all(reply(answer).as_bytes()).await.is_ok() {
                given(&mcp, &hello.session, said);
            }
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

/// What a session's hooks hand it: the inbox's messages, then the PR watcher's line; and the watcher's lines in it,
/// for `given` once the answer is written.
async fn hooked(mcp: &Mcp, session: &str) -> Result<(String, Vec<String>), AppError> {
    let inbox = mcp.inbox.take(session).await?;
    let said = mcp.notify.peek(session).await;
    let line = if said.is_empty() {
        String::new()
    } else {
        crate::local::notify::line(&said)
    };
    let text = [inbox, line]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok((text, said))
}

/// The watcher's lines a hook's written answer handed over: no longer waiting to be typed.
fn given(mcp: &Mcp, session: &str, said: Vec<String>) {
    if !said.is_empty() {
        mcp.notify.given(session, said);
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
        // No gate. An unattended session (setup, group, verifier) goes on, since Claude Code's own "proceed?" dialog
        // would wait in a terminal no one watches; the reader's own sessions (New issue, repository, ordinary) keep it.
        Ok(None) => {
            use crate::local::terminals::{GROUP, REVIEW, SETUP, VERIFY};
            return match mcp.terminals.purpose_state(session).await {
                Ok(Some((p, _))) if matches!(p.as_str(), SETUP | GROUP | VERIFY | REVIEW) => {
                    json!({ "decision": "approved", "feedback": "" })
                }
                _ => json!({}),
            };
        }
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
            "Ask the reader the questions the issue leaves open, each with options and your recommended answer; three at most unless a later one gives its reason.              Waits for their answers and returns them, notes included.",
            json!({
                "type": "object",
                "properties": { "questions": { "type": "array", "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "prompt": { "type": "string", "description": "The question." },
                        "description": { "type": "string", "description": "Context the reader needs to answer." },
                        "options": { "type": "array", "items": option },
                        "recommended": { "type": "array", "items": { "type": "string" }, "description": "The ids of the options you recommend: required, so the reader can accept the question as is." },
                        "reason": { "type": "string", "description": "Required from the fourth question on: why the code can't answer it. Shown to the reader with the question." },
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
            "goal_covers",
            "Name the other issues this goal's work covers besides its own (from issue_find or issue_list): when its \
             pull request merges, they close with its own issue. Call it while setting up the goal (or working on its \
             group); naming one again is harmless.",
            json!({
                "type": "object",
                "properties": { "issues": { "type": "array", "items": { "type": "string" }, "description": ID_DOC } },
                "required": ["issues"]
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
/// A repository session's own tools: it sets goals up and works on their groups itself, the reader deciding on the
/// goal page.
/// The tools a session of `purpose` sees ("" for an ordinary one).
fn tools_for(purpose: &str) -> Vec<Tool> {
    let mut tools = vec![];
    // A review session reports once: its tool, and the shared ones to read CI and record issues.
    if purpose == crate::local::terminals::REVIEW {
        tools.push(record_review_tool());
        tools.extend(ledger_tools());
        return tools;
    }
    // A verifier proposes and builds nothing: its round's tools, and the shared ones to read CI and record issues.
    if purpose == crate::local::terminals::VERIFY {
        tools.extend(verify_tools());
        tools.extend(ledger_tools());
        return tools;
    }
    if purpose == crate::local::terminals::REPO {
        tools.extend(repo_tools());
        tools.extend(setup_tools());
        tools.extend(group_tools());
    } else if !purpose.is_empty() {
        tools.push(propose_issue());
        tools.extend(setup_tools());
        tools.extend(group_tools());
    }
    tools.extend(ledger_tools());
    tools.push(propose_itsaplan());
    tools
}

fn propose_itsaplan() -> Tool {
    tool(
        "propose_itsaplan",
        "Ask the reader to let Anvil write to itsaplan, their project tracker: create an issue, comment on one,          move one to another column, or (bulk) set an initiative or a priority on several issues at once. One request          waits at a time: a new one withdraws the one before. Anvil checks the request with itsaplan, shows it to the reader and waits for          their decision: approved (Anvil makes it and says what it made), denied with feedback (nothing is written),          or cancelled. You never get itsaplan's key.",
        json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["create", "comment", "move", "bulk"] },
                "issues": { "type": "array", "items": { "type": "string" }, "description": "bulk: the issues' keys, all in one project." },
                "initiative": { "type": "string", "description": "bulk: the initiative's name; made in the project if it has none by that name." },
                "priority": { "type": "string", "enum": ["urgent", "high", "medium", "low"], "description": "bulk: the priority to set." },
                "issue": { "type": "string", "description": "comment, move: the issue's key, like ANV-12." },
                "project": { "type": "string", "description": "create: the project's key (ANV) or ref (core.ANV)." },
                "title": { "type": "string", "description": "create: the new issue's title." },
                "body": { "type": "string", "description": "create: the description; comment: the comment. Markdown." },
                "column": { "type": "string", "description": "move: the column's name, like Done." }
            },
            "required": ["action"]
        }),
    )
}

/// `propose_itsaplan`'s answer to the agent.
fn itsaplan_reply(answer: &Answer) -> String {
    match answer {
        Answer::Decided {
            decision: Decision::DECISION_DENY,
            feedback,
            ..
        } => format!(
            "denied: the reader denied this write; nothing was written to itsaplan. Do not ask again unless their              feedback says to.\n\n# Feedback\n\n{feedback}"
        ),
        Answer::Decided { feedback, json, .. } if feedback.is_empty() => {
            format!("approved: {json}")
        }
        Answer::Decided { feedback, json, .. } => {
            format!("approved: {json}\n\n# Feedback\n\n{feedback}")
        }
        Answer::Cancelled => {
            "cancelled: the request was withdrawn without a decision; nothing was written.".into()
        }
    }
}

/// The names of the tools a repository session sees: what its commands may name.
pub fn repo_tool_names() -> Vec<String> {
    tools_for(crate::local::terminals::REPO)
        .into_iter()
        .map(|t| t.name.into_owned())
        .collect()
}

fn repo_tools() -> Vec<Tool> {
    let issue = json!({ "type": "string", "description": ID_DOC });
    vec![
        tool(
            "queue_list",
            "For the orchestrator (Orchestrate switch on): this repository's work queue, running first, then queued in \
             order, and what's left of your budget.",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "queue_add",
            "For the orchestrator: queue an open issue of this repository at the end, as a one-shot (one group, no \
             interview, facts or verifier) or a goal. Counts against your budget. Check first that main hasn't done \
             it already.",
            json!({
                "type": "object",
                "properties": {
                    "issue": issue,
                    "one_shot": { "type": "boolean", "description": "A one-shot rather than a goal." }
                },
                "required": ["issue", "one_shot"]
            }),
        ),
        tool(
            "queue_move",
            "For the orchestrator: move a queued issue of this repository to index `to` among the queued ones (0 is \
             next).",
            json!({
                "type": "object",
                "properties": { "issue": issue, "to": { "type": "integer", "minimum": 0 } },
                "required": ["issue", "to"]
            }),
        ),
        tool(
            "queue_remove",
            "For the orchestrator: take a queued issue of this repository out of the queue (a running one stays).",
            json!({ "type": "object", "properties": { "issue": issue }, "required": ["issue"] }),
        ),
        tool(
            "decide",
            "For the point of contact that answers everything (Settings › Terminals): decide a proposal that waits on \
             the reader, in their place. inbox_read lists what waits (an interview, facts, a plan, a group's plan, an \
             issue), each by the session that proposed it. Read it, decide as the reader would, and say why in \
             `feedback`: the reader reads every decision in the goal's history. Merging and itsaplan writes stay the \
             reader's. Stop for the reader only when something needs a person to fix it (a credential, a host down), \
             never to pick an option. To accept a correction of a goal's fact instead, give `goal` and `correction` \
             (its issue id): its wording then replaces the fact's for the verifier.",
            json!({
                "type": "object",
                "properties": {
                    "session": { "type": "string", "description": "The proposing session's id." },
                    "goal": { "type": "string", "description": "A correction's goal." },
                    "correction": { "type": "string", "description": "The correction's issue id, to accept it." },
                    "decision": { "type": "string", "enum": ["approve", "revise"] },
                    "feedback": { "type": "string", "description": "Markdown: why, and for revise what to change." },
                    "answers": { "type": "array", "description": "An interview: one answer per question.", "items": {
                        "type": "object",
                        "properties": { "question": { "type": "string", "description": "The question's id." },
                                        "answer": { "type": "string" } },
                        "required": ["question", "answer"]
                    } }
                },
                "required": ["decision", "feedback"]
            }),
        ),
        tool(
            "merge_pr",
            "For the point of contact, only when the reader turned \"merges PRs\" on (Settings › Agents): merge a running \
             queued item's pull request. Anvil checks every gate first and refuses, saying which, while CI is red or \
             pending at its head, an important review finding has no verdict, the verifier hasn't approved its head \
             (a goal), the PR is WIP, or the reader marked the item \"I merge this one\". Give why it is ready in \
             `reason`: Anvil says it in the Orchestration thread. To hold one instead, say why there with inbox_send.",
            json!({
                "type": "object",
                "properties": {
                    "issue": { "type": "string", "description": ID_DOC },
                    "reason": { "type": "string", "description": "Why it is ready to merge." }
                },
                "required": ["issue", "reason"]
            }),
        ),
        tool(
            "tick_step",
            "For the point of contact that answers everything: tick a running group's next step in the reader's place \
             when its verify command can't pass as written (a wrong path, a platform difference) and the work is done. \
             First run the corrected command yourself in the group's worktree and see it pass; give that command and \
             why the step's own verify can't pass. Recorded as your decision, with both, in the goal's history and \
             the Orchestration thread. Never for a step whose work isn't done.",
            json!({
                "type": "object",
                "properties": {
                    "goal": { "type": "string", "description": "The goal's id." },
                    "step": { "type": "string", "description": "The step's id, N.M: the group's next step." },
                    "command": { "type": "string", "description": "The corrected command you ran, which passed." },
                    "reason": { "type": "string", "description": "Why the step's own verify can't pass." }
                },
                "required": ["goal", "step", "command", "reason"]
            }),
        ),
        tool(
            "goal_create",
            "Create a goal from a saved issue of this repository and set it up yourself, as Anvil's goal-setup skill says: \
             propose_interview, propose_facts and propose_plan each wait for the reader on the goal page. Once the \
             plan is approved, the goal is ready.",
            json!({
                "type": "object",
                "properties": { "issue": { "type": "string", "description": "The issue's id." } },
                "required": ["issue"]
            }),
        ),
        tool(
            "group_start",
            "Start group n of a ready goal of this repository and work on it yourself: Anvil makes its worktree and \
             branch (no new session). Work in that worktree, as Anvil's group-session skill says: complete_step each \
             step, then finish_group, which closes the group when it passes. The goal's approved plan is the group's \
             plan: no plan mode, no approval.",
            json!({
                "type": "object",
                "properties": {
                    "goal": { "type": "string", "description": "The goal's id." },
                    "n": { "type": "integer", "description": "The group's number." }
                },
                "required": ["goal", "n"]
            }),
        ),
        tool(
            "group_close",
            "Close the group this session works on, once finish_group said finished but didn't close it (a Close that \
             refused, now fixed): Anvil checks the commits, pushes the branch and opens its pull request.",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "goal_end",
            "End a goal here, as the goal page's End goal: between groups only; the groups not done are carried \
             forward, for goal_continue.",
            json!({
                "type": "object",
                "properties": {
                    "goal": { "type": "string", "description": "The goal's id." },
                    "reason": { "type": "string", "description": "Why it ends here." }
                },
                "required": ["goal", "reason"]
            }),
        ),
        tool(
            "goal_continue",
            "Continue an ended or done goal as a new goal that you set up yourself, as the goal page's Continue as new \
             goal: the reply is what its setup starts from (the old goal's groups, deviations, corrections and facts).",
            json!({
                "type": "object",
                "properties": { "goal": { "type": "string", "description": "The ended or done goal's id." } },
                "required": ["goal"]
            }),
        ),
        tool(
            "group_adopt",
            "Record group n of a ready goal as done outside the recorded flow, by its merged pull request: a group not \
             started, or the one this session runs whose work merged outside its Close (no finish_group in flight).",
            json!({
                "type": "object",
                "properties": {
                    "goal": { "type": "string", "description": "The goal's id." },
                    "n": { "type": "integer", "description": "The group's number." },
                    "pr": { "type": "string", "description": "The merged pull request's url." }
                },
                "required": ["goal", "n", "pr"]
            }),
        ),
    ]
}

fn group_tools() -> Vec<Tool> {
    let none = json!({ "type": "object", "properties": {} });
    vec![
        tool(
            "propose_steps",
            "A one-shot's group (its brief lists no steps): before changing anything, propose your plan (markdown) with \
             each step on its own line, `- [ ] <what to do> — verify: `<command>`` (or `— verify: evidence`). Anvil \
             refuses it at once with every issue; a valid plan waits for the reader's decision. Approved, its step \
             lines are the group's steps: complete_step each in order. Denied: revise with the feedback and propose \
             again.",
            json!({
                "type": "object",
                "properties": { "markdown": { "type": "string", "description": "The plan, with its step lines." } },
                "required": ["markdown"]
            }),
        ),
        tool(
            "correct_verify",
            "The next step's approved verify command is wrong (it names a file the repository doesn't track, a test \
             line that moved, a command wrong for this platform): propose the corrected command and why. Never work \
             around a wrong verify. It waits for a decision, by the reader or the point of contact; approved, the \
             step's verify is the new command: complete_step runs it.",
            json!({
                "type": "object",
                "properties": {
                    "step": { "type": "string", "description": "The next step's id, N.M." },
                    "verify": { "type": "string", "description": "The corrected verify command." },
                    "reason": { "type": "string", "description": "Why the approved command is wrong." }
                },
                "required": ["step", "verify", "reason"]
            }),
        ),
        tool(
            "group_status",
            "This group's steps (id, text, verify command, done, the last verify output) and the next open step.",
            none,
        ),
        tool(
            "complete_step",
            "Complete the next open step: Anvil runs its verify command in this worktree (up to 10 minutes) and ticks \
             the step only when it exits 0. A failing verify returns its output: fix the cause and call again. Only \
             the next step is accepted. A manual step you check and tick yourself, with `evidence`: what you checked \
             and saw. Only one you can't check goes to the reader, with `ask`: what they should check and how, as a \
             blocker in their inbox.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The step id, N.M." },
                    "evidence": { "type": "string", "description": "A manual step: what you checked and saw." },
                    "ask": { "type": "string", "description": "A manual step you can't check yourself: what the reader should check and how (markdown). It becomes a blocker in their inbox." }
                },
                "required": ["id"]
            }),
        ),
        tool(
            "record_plan",
            "Before the first step: your plan for this group (markdown), shown with the group on the goal page. No \
             approval: the goal's approved plan is the group's, and this says how you go about it. Then complete_step \
             each step.",
            json!({
                "type": "object",
                "properties": { "plan": { "type": "string" } },
                "required": ["plan"]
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
            "Once every step passes and everything is committed: Anvil pushes the group's commits to the goal's \
             pull request (opened as `WIP: <goal title>` when the goal has none) and, the first time, runs one AI \
             review of them while CI runs there; it answers once both are done. No test runs on this machine. Red \
             CI: the failing checks with their job ids (read them with job_log); fix and call again. Findings: call \
             record_verdicts, fix every Confirmed and Partly one with a test, then call finish_group again (CI only, \
             no second review). `finished`: the group is closed too (branch \
             pushed, the goal's pull request opened or updated), and the goal's next group has started in this \
             session, worktree and branch: read its brief and go on. After a verifier rejected the goal: once your fix is \
             committed, Anvil pushes it and starts the next verifier round (no review, no CI wait). Notes: short notes for the \
             pull request (what changed, anything the reviewer should know).",
            json!({
                "type": "object",
                "properties": { "notes": { "type": "string" } },
                "required": ["notes"]
            }),
        ),
        tool(
            "record_verdicts",
            "After finish_group's review: a markdown report giving each finding a verdict (Confirmed / Partly / Not a \
             bug / Intended) with concise code evidence, and whether the change introduced it, it was there before, \
             or it is deliberate scope. Kept with the goal and put in the pull request. Record it before fixing.",
            json!({
                "type": "object",
                "properties": { "report": { "type": "string" } },
                "required": ["report"]
            }),
        ),
    ]
}

/// A verifier's tools (goals/a-verifier-agent-per-goal-it-proves-each), for verify sessions only.
/// A review session's one tool (.ai/review-session.md).
fn record_review_tool() -> Tool {
    tool(
        "record_review",
        "Your review of the group, once: `output` is the review ({\"findings\": [...], \"summary\": {...}}: each \
         finding's file, line, end_line, severity important | nit | pre_existing, description and reasoning; an empty \
         findings list when the commits are correct), and `facts` a verdict on each of the group's facts: APPROVE \
         with the evidence, or REJECT with what you expected and what you found. Anvil ends this session when it \
         records it.",
        json!({
            "type": "object",
            "properties": {
                "output": {
                    "type": "object",
                    "properties": {
                        "findings": { "type": "array", "items": { "type": "object" } },
                        "summary": { "type": "object" }
                    },
                    "required": ["findings", "summary"]
                },
                "facts": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string" },
                            "verdict": { "type": "string", "enum": ["APPROVE", "REJECT"] },
                            "evidence": { "type": "string" }
                        },
                        "required": ["id", "verdict", "evidence"]
                    }
                }
            },
            "required": ["output", "facts"]
        }),
    )
}

pub fn verify_tools() -> Vec<Tool> {
    vec![
        tool(
            "verify_status",
            "The round: the PR's head, its CI there, every fact of the goal with your verdict so far, and what is \
             still to record. The first call waits for CI at the head (minutes); later calls answer at once.",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "record_fact",
            "Your verdict on one fact of the goal, replacing an earlier one: APPROVE (the code at the head makes it \
             true), REJECT (it does not: give expected and got), INCOMPLETE (you could not decide: say why) or LIMIT \
             (the code is right as far as anything here can show, but something outside it keeps the fact from being \
             proven here, such as a sandbox that can't open a terminal: say what, and what you checked instead; the \
             round goes forward and the PR lists it as a known limit), with \
             concise evidence (files, tests, CI jobs).",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The fact's id." },
                    "verdict": { "type": "string", "enum": ["APPROVE", "REJECT", "INCOMPLETE", "LIMIT"] },
                    "evidence": { "type": "string" },
                    "expected": { "type": "string", "description": "REJECT: what the fact needs." },
                    "got": { "type": "string", "description": "REJECT: what the code does." }
                },
                "required": ["id", "verdict", "evidence"]
            }),
        ),
        tool(
            "verify_conclude",
            "Once every fact has a verdict and CI is known at the head: Anvil ends the round. Approved only when \
             every fact is APPROVE and CI is green or there is none; otherwise rejected, with what failed. Refused, \
             listing what is missing, before that.",
            json!({ "type": "object", "properties": {} }),
        ),
    ]
}

/// The tools of every agent session (goals/workflow-in-app): issues through Anvil, and CI read for the agent.
fn ledger_tools() -> Vec<Tool> {
    vec![
        tool(
            "inbox_read",
            "Read Anvil's inbox: everything waiting for the reader, and the threads where the reader and Anvil's \
             agent sessions write to each other. Without `thread`: this session's repository's inbox (or \
             `repository`'s), oldest first: its open threads, the proposals waiting for the reader's decision (issue, \
             interview, facts, plan, itsaplan write), the manual steps groups asked the reader to tick and red CI \
             cards, each with its kind, its issue, PR or goal, when it arrived and what it waits on; then the threads \
             elsewhere that tag you, the running sessions you can tag, and a last line counting what waits in other \
             repositories. With `thread`: its messages, oldest first. With `proposal` (the point of contact that \
             answers everything): that session's waiting proposal in full, to decide with decide.",
            json!({
                "type": "object",
                "properties": {
                    "thread": { "type": "string", "description": "A thread's id, to read its messages." },
                    "repository": { "type": "string", "description": "A folder in the repository whose threads to list; this session's when left out." },
                    "proposal": { "type": "string", "description": "The point of contact that answers everything: a proposing session's id, to read its waiting proposal in full (the plan, the interview's questions, the facts) before you decide it." }
                }
            }),
        ),
        tool(
            "inbox_send",
            "Write in Anvil's inbox: anything that needs the reader goes there, and a session you tag gets the message. \
             Information only: a message changes nothing else (it approves, ticks, closes or cancels nothing). Tags \
             reach only running sessions; the inbox never starts one. After 3 agent messages in a thread since the \
             reader last wrote, the next waits for the reader's OK. Without `thread`, starts a thread in this \
             session's repository.",
            json!({
                "type": "object",
                "properties": {
                    "thread": { "type": "string", "description": "The thread to write in; leave out to start one." },
                    "subject": { "type": "string", "description": "A new thread's subject, one line (default: the body's first line)." },
                    "body": { "type": "string", "description": "Markdown. Link issues, PRs, goals and sessions by URL or id." },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Running session ids to give the message to (inbox_read lists them)." },
                    "questions": {
                        "type": "array",
                        "description": "Questions for the reader, answered with choices in the inbox; the answers come back to you as a message.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "prompt": { "type": "string" },
                                "multiple": { "type": "boolean", "description": "Several choices may be picked." },
                                "options": { "type": "array", "items": { "type": "object", "properties": {
                                    "id": { "type": "string" }, "label": { "type": "string" } }, "required": ["id", "label"] } }
                            },
                            "required": ["id", "prompt", "options"]
                        }
                    }
                },
                "required": ["body"]
            }),
        ),
        tool(
            "code_search",
            "Search a repository's files by keywords, ranked by BM25 (SQLite FTS5, porter stemming; no embeddings). \
             Gitignored, binary and over-1 MiB files are left out. The index is built on a repository's first search \
             and kept current as files change. Each hit is one line: path:line: the line's text.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Keywords; every term must appear in the hit's 80-line window." },
                    "repository": { "type": "string", "description": "A folder in the Git repository (or worktree) to search; this session's folder when left out." },
                    "limit": { "type": "integer", "description": "At most this many hits (default 20, at most 100)." }
                },
                "required": ["query"]
            }),
        ),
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
                    "goal": { "type": "string", "description": "A correction to another goal than this session's: its id." },
                    "group": { "type": "integer", "description": "A correction that adds work: the group (not started or running) its steps join." },
                    "lane": { "type": "string", "description": "Its itsaplan lane (an initiative of the linked project, by name), for its filing." },
                    "priority": { "type": "string", "enum": ["urgent", "high", "medium", "low"], "description": "Its itsaplan priority, for its filing." },
                    "steps": {
                        "type": "array",
                        "description": "A correction that adds work: its steps, added to `group` after the group's own, so the group's finish waits for them. Leave out verify for a step checked with evidence.",
                        "items": {
                            "type": "object",
                            "properties": { "text": { "type": "string" }, "verify": { "type": "string", "description": "The command that proves it." } },
                            "required": ["text"]
                        }
                    }
                },
                "required": ["type", "title", "body"]
            }),
        ),
        tool(
            "issue_set_lane",
            "Set an Anvil issue's itsaplan lane (an initiative of the linked project, by name) and priority. Not filed \
             yet: kept, and its filing (File on itsaplan, or File all) sets them on the new itsaplan issue. Filed: set \
             on itsaplan at once. A field left out keeps its value; an empty lane clears it.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": ID_DOC },
                    "lane": { "type": "string" },
                    "priority": { "type": "string", "enum": ["urgent", "high", "medium", "low", ""] }
                },
                "required": ["id"]
            }),
        ),
        tool(
            "issue_comment",
            "Comment on an Anvil issue; kept in its history.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string", "description": ID_DOC }, "body": { "type": "string", "description": "Markdown." } },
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
                    "id": { "type": "string", "description": ID_DOC },
                    "state": { "type": "string", "enum": ["open", "in_progress", "closed", "parked"] },
                    "reason": { "type": "string", "description": "Why it is parked." },
                    "evidence": { "type": "string", "description": "What closed it: a note, or the PR's url." }
                },
                "required": ["id", "state"]
            }),
        ),
        tool(
            "issue_link_pr",
            "Link a pull request to an Anvil issue: every PR that is part of its work, one call each (a group's Close \
             links its own PR already). The issue closes when all its linked PRs have merged.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": ID_DOC },
                    "url": { "type": "string", "description": "The PR's page on the configured Forgejo: https://<forgejo>/owner/name/pulls/1." }
                },
                "required": ["id", "url"]
            }),
        ),
        tool(
            "issue_history",
            "An Anvil issue's whole record as markdown: the issue, its type and state, evidence, each proposal and \
             decision, the conversation it came from, and every change and comment with who made it. `id` is its id, \
             a prefix of it, or its itsaplan key (ANV-12).",
            json!({ "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] }),
        ),
        tool(
            "timings",
            "An Anvil issue's times as JSON, for evals: each stretch in a state (started_ms, ended_ms; 0 while it \
             lasts), each state's total ms, lead_ms (first state to closed) and cycle_ms (in progress to closed), 0 \
             while not closed. With each of its goals: the same for the goal (setup, group N, verify, waiting, done), \
             and every span of its work (group runs, step verifies, finish rounds, pushes, CI waits, reviews). `id` \
             is its id, a prefix of it, or its itsaplan key (ANV-12).",
            json!({ "type": "object", "properties": { "id": { "type": "string", "description": ID_DOC } }, "required": ["id"] }),
        ),
        tool(
            "pr_comment",
            "Comment on your goal's pull request (markdown): Anvil posts it on Forgejo. No session edits a PR's title or \
             description: Anvil writes those, and each group's report is its own comment.",
            json!({ "type": "object", "properties": { "body": { "type": "string" } }, "required": ["body"] }),
        ),
        tool(
            "issue_find",
            "Find Anvil issues by id prefix, itsaplan key (ANV-12) or title words (all of them, any order): each \
             with its id, title, type, state, itsaplan key, lane and priority.",
            json!({ "type": "object", "properties": { "query": { "type": "string" } }, "required": ["query"] }),
        ),
        tool(
            "issue_list",
            "This repository's Anvil issues, newest first, from Anvil's records: each with its id, title, type, \
             state, itsaplan key, lane and priority. Every filter is optional; given ones must all match.",
            json!({
                "type": "object",
                "properties": {
                    "lane": { "type": "string", "description": "The itsaplan lane's name (any case)." },
                    "state": { "type": "string", "description": "open | in_progress | closed | parked" },
                    "type": { "type": "string", "description": "bug | work | idea | correction" },
                    "filed": { "type": "boolean", "description": "Filed (on Forgejo or itsaplan), or only saved in Anvil." },
                    "goal": { "type": "string", "description": "The goal's id, or a prefix of it, the issue was recorded in." }
                }
            }),
        ),
        tool(
            "ci_status",
            "The checks on Forgejo for this session's branch head (pushed), a pull request, or any commit or branch \
             (`ref`, like main): each job's name, state and job id. With `wait`, answers once nothing is pending or \
             running, instead of polling. Anvil reads them on your behalf.",
            json!({
                "type": "object",
                "properties": {
                    "pr": { "type": "integer", "description": "A pull request number in this repository; leave out for the branch head." },
                    "ref": { "type": "string", "description": "A full commit sha or a branch (main) to read instead of the branch head." },
                    "wait": { "type": "boolean", "description": "Answer when the run has ended (checked every 5 s)." }
                }
            }),
        ),
        tool(
            "job_log",
            "One job's log from ci_status: its failing tests first (each with where and why), then the log's last 200 \
             lines, or all of it with `full`; or one step of it. Anvil's stored log, or read from Forgejo when it \
             isn't stored yet.",
            json!({
                "type": "object",
                "properties": {
                    "job": { "type": "integer", "description": "The job id from ci_status." },
                    "step": { "type": "integer", "description": "One step's number; leave out for every step." },
                    "full": { "type": "boolean", "description": "The whole log after the failing tests, not its last 200 lines." },
                    "pr": { "type": "integer", "description": "The pull request ci_status read; leave out for the branch head." },
                    "ref": { "type": "string", "description": "The commit or branch ci_status read." }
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
            "goal_status",
            "A goal's status: its progress and issue; each group's state, session, branch, PR and steps; and what it \
             waits on (the reader's decision on a proposal, a step, a group to start or close, a PR to merge). Name \
             `goal` or `issue`; neither lists the goals that are neither done nor ended. Read-only.",
            json!({
                "type": "object",
                "properties": {
                    "goal": { "type": "string", "description": "A goal id." },
                    "issue": { "type": "string", "description": "An issue (its id, a prefix of it, or its itsaplan key): its live goal, else its latest." }
                }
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

/// What every session with Anvil's MCP server is told when it connects (pi's sessions get the same through Anvil's
/// extension, `kit/pi/anvil-inbox.ts`).
pub const INSTRUCTIONS: &str = "Anvil's inbox: bring anything that needs the reader (a question, a decision, a \
     blocker, a finding to look at) to Anvil's inbox with inbox_send. inbox_read shows the whole inbox: the threads, \
     the proposals waiting for the reader, the manual steps asked of them and red CI, for this repository, and a count of \
     what waits elsewhere; with a thread, its messages. Messages for you arrive on their own.";

impl ServerHandler for Mcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                // The relay says the list changed when it reconnects to a restarted (perhaps rebuilt) Anvil.
                .enable_tool_list_changed()
                .build(),
        )
        .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        // The shared tools, plus proposals, setup and groups only for a session Anvil knows has a purpose: an ordinary
        // terminal session, or one it cannot confirm yet, lists only what it could call.
        let purpose = self
            .terminals
            .agent_session(&self.session)
            .await
            .map(|(purpose, _, _)| purpose)
            .unwrap_or_default();
        Ok(ListToolsResult::with_all_items(tools_for(&purpose)))
    }

    /// Every call, and while it works, a progress notification at once and then every `PROGRESS_EVERY`, when the client
    /// asked for progress (a `progressToken`).
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let Some(token) = context.meta.get_progress_token() else {
            return self.call(request, context).await;
        };
        let (peer, cancelled) = (context.peer.clone(), context.ct.clone());
        let name = request.name.to_string();
        let call = self.call(request, context);
        tokio::pin!(call);
        let mut every = tokio::time::interval(PROGRESS_EVERY);
        // A notify that stalled (the client stopped reading) is followed by one more, not a burst of the missed ones.
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut n = 0.0;
        loop {
            tokio::select! {
                done = &mut call => return done,
                // The client cancelled: a tool that runs on regardless (finish_group) is no longer reported.
                () = cancelled.cancelled() => return call.await,
                _ = every.tick() => {
                    n += 1.0;
                    let note = ProgressNotificationParam::new(token.clone(), n)
                        .with_message(format!("{name} is still working"));
                    // A client that left stops hearing it; the call itself ends on its own.
                    if let Err(e) = peer.notify_progress(note).await {
                        eprintln!("anvil: telling the session {name} is working failed: {e}");
                    }
                }
            }
        }
    }
}

impl Mcp {
    async fn call(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let session = self.session.clone();
        let name = request.name.to_string();
        if matches!(
            name.as_str(),
            "group_status"
                | "complete_step"
                | "record_deviation"
                | "record_plan"
                | "finish_group"
                | "record_verdicts"
        ) {
            return self.call_group_tool(&name, request, session).await;
        }
        if name == "record_review" {
            let args = serde_json::Value::Object(request.arguments.unwrap_or_default());
            return match self.record_review(&args, &session).await {
                Ok(t) => text(t),
                Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
                    Ok(CallToolResult::error(vec![ContentBlock::text(m)]).into())
                }
                Err(e) => Err(McpError::internal_error(format!("{e:?}"), None)),
            };
        }
        if matches!(
            name.as_str(),
            "verify_status" | "record_fact" | "verify_conclude"
        ) {
            let args = serde_json::Value::Object(request.arguments.unwrap_or_default());
            return match self.call_verify_tool(&name, &args, &session).await {
                Ok(t) => text(t),
                Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
                    Ok(CallToolResult::error(vec![ContentBlock::text(m)]).into())
                }
                Err(e) => Err(McpError::internal_error(format!("{e:?}"), None)),
            };
        }
        if name.starts_with("queue_") {
            let args = serde_json::Value::Object(request.arguments.unwrap_or_default());
            return match self.queue_tool(&name, &args, &session).await {
                Ok(t) => text(t),
                Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
                    Ok(CallToolResult::error(vec![ContentBlock::text(m)]).into())
                }
                Err(e) => Err(McpError::internal_error(format!("{e:?}"), None)),
            };
        }
        if matches!(name.as_ref(), "decide" | "tick_step" | "merge_pr") {
            let args = serde_json::Value::Object(request.arguments.unwrap_or_default());
            let done = match name.as_ref() {
                "decide" => self.decide(&args, &session).await,
                "tick_step" => self.contact_tick(&args, &session).await,
                _ => self.contact_merge(&args, &session).await,
            };
            return match done {
                Ok(t) => text(t),
                Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
                    Ok(CallToolResult::error(vec![ContentBlock::text(m)]).into())
                }
                Err(e) => Err(McpError::internal_error(format!("{e:?}"), None)),
            };
        }
        if name == "goal_covers" {
            let args = serde_json::Value::Object(request.arguments.unwrap_or_default());
            return match self.goal_covers(&args, &session).await {
                Ok(t) => text(t),
                // What the agent must fix is its tool result, not a protocol error.
                Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
                    Ok(CallToolResult::error(vec![ContentBlock::text(m)]).into())
                }
                Err(e) => Err(McpError::internal_error(format!("{e:?}"), None)),
            };
        }
        if matches!(
            name.as_str(),
            "goal_create"
                | "group_start"
                | "group_adopt"
                | "group_close"
                | "goal_end"
                | "goal_continue"
        ) {
            let args = serde_json::Value::Object(request.arguments.unwrap_or_default());
            return match self.call_repo_tool(&name, &args, &session).await {
                Ok(t) => text(t),
                // What the agent must fix is its tool result, not a protocol error.
                Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
                    Ok(CallToolResult::error(vec![ContentBlock::text(m)]).into())
                }
                Err(e) => Err(McpError::internal_error(format!("{e:?}"), None)),
            };
        }
        if matches!(
            name.as_str(),
            "issue_create"
                | "issue_comment"
                | "issue_set_state"
                | "issue_set_lane"
                | "issue_link_pr"
                | "issue_history"
                | "timings"
                | "pr_comment"
                | "issue_find"
                | "issue_list"
                | "ci_status"
                | "job_log"
                | "review_status"
                | "review_findings"
                | "goal_status"
                | "code_search"
                | "inbox_read"
                | "inbox_send"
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
        if name == "propose_itsaplan" {
            let args = request.arguments.unwrap_or_default();
            let field = |k: &str| {
                args.get(k)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_owned()
            };
            if self.terminals.agent_session(&session).await.is_none() {
                return Err(McpError::invalid_request(
                    "propose_itsaplan works only in a running session started by Anvil.",
                    None,
                ));
            }
            let ask = crate::itsaplan::Ask {
                action: field("action"),
                issue: field("issue"),
                project: field("project"),
                title: field("title"),
                body: field("body"),
                column: field("column"),
                issues: args
                    .get("issues")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|k| k.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
                initiative: field("initiative"),
                priority: field("priority"),
            };
            let write = match self.itsaplan.ask(ask).await {
                Ok(w) => w,
                // What the agent must fix is its tool result, not a protocol error.
                Err(AppError::Invalid(m) | AppError::Precondition(m) | AppError::Host(m, _)) => {
                    return Ok(CallToolResult::error(vec![ContentBlock::text(m)]).into());
                }
                Err(e) => return Err(McpError::internal_error(format!("{e:?}"), None)),
            };
            let answer = self
                .wait(
                    &session,
                    self.issues.put(write.proposal(&session)),
                    &context,
                )
                .await;
            return text(itsaplan_reply(&answer));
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
            "propose_steps" => "draft",
            "correct_verify" => "verify",
            _ => {
                return Err(McpError::invalid_params(
                    format!("No tool named {name}"),
                    None,
                ));
            }
        };
        let purposes: &[&str] = match kind {
            "draft" | "verify" => &[
                crate::local::terminals::GROUP,
                crate::local::terminals::REPO,
            ],
            _ => &[
                crate::local::terminals::SETUP,
                crate::local::terminals::REPO,
            ],
        };
        if !self.is_one_of(&session, purposes).await {
            return Err(McpError::invalid_request(
                format!(
                    "{name} works only in a running {} session started by Anvil.",
                    match kind {
                        "draft" | "verify" => "group or repository",
                        _ => "goal setup or repository",
                    }
                ),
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
            "draft" => {
                let md = args["markdown"].as_str().unwrap_or_default();
                match self.goals.propose_draft(&session, md).await {
                    Ok(Some(p)) => Ok(p),
                    Ok(None) => Err(AppError::Precondition(
                        "No group of yours is running: propose_steps is for a one-shot's group session.".into(),
                    )),
                    Err(e) => Err(e),
                }
            }
            "verify" => {
                let arg = |k: &str| args[k].as_str().unwrap_or_default().to_owned();
                self.goals
                    .propose_verify(&session, &arg("step"), &arg("verify"), &arg("reason"))
                    .await
            }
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
        // Made again after a restart: a decision taken meanwhile is the answer at once.
        let answer = match self.goals.stored_answer(&proposal).await {
            Ok(Some(answer)) => answer,
            Ok(None) => {
                self.wait(&session, self.goals.put(proposal), &context)
                    .await
            }
            Err(e) => return Err(McpError::internal_error(format!("{e:?}"), None)),
        };
        text(crate::local::goals::reply(kind, &answer))
    }
}

impl Mcp {
    /// Whether `session` is a running session Anvil started with one of `purposes`.
    async fn is_one_of(&self, session: &str, purposes: &[&str]) -> bool {
        for purpose in purposes {
            if self
                .terminals
                .purpose_session(session, purpose)
                .await
                .is_some()
            {
                return true;
            }
        }
        false
    }

    /// goal_create, group_start and group_adopt: only for a repository session, on its own repository's goals.
    async fn call_repo_tool(
        &self,
        name: &str,
        args: &serde_json::Value,
        session: &str,
    ) -> Result<String, AppError> {
        let Some((kind, repo)) = self
            .terminals
            .purpose_session(session, crate::local::terminals::REPO)
            .await
        else {
            return Err(AppError::Precondition(format!(
                "{name} works only in a running repository session started by Anvil."
            )));
        };
        let field = |k: &str| args[k].as_str().unwrap_or_default().to_owned();
        let n = args["n"].as_i64().unwrap_or_default();
        // The reader's Close, done by the session: only its own running group, which finish_group finished.
        if name == "group_close" {
            // close() refuses anything but its own running group with every step passed and finish_group finished.
            let verifier = self.goals.close_group(session).await?;
            return Ok(format!(
                "closed: Anvil pushed the branch and opened the pull request; the reader reviews and merges it. \
                 {verifier}"
            )
            .trim_end()
            .to_owned());
        }
        // The folder the issue or goal belongs to must be this session's repository.
        let cwd = match name {
            "goal_create" => self
                .issues
                .get(&field("issue"))
                .await?
                .issue
                .as_option()
                .map(|i| i.cwd.clone()),
            _ => self
                .goals
                .get(&field("goal"))
                .await?
                .goal
                .as_option()
                .map(|g| g.cwd.clone()),
        }
        .unwrap_or_default();
        if crate::local::main_checkout(&cwd).await.ok().as_deref() != Some(repo.as_str()) {
            return Err(AppError::Precondition(format!(
                "That belongs to {cwd}, not to this session's repository {repo}."
            )));
        }
        // Its own setup doesn't load Anvil's skills: the replies name their files.
        let skill = |name: &str| {
            self.terminals
                .cli()
                .skill_file(kind, name)
                .display()
                .to_string()
        };
        match name {
            "goal_create" => {
                let goal = self
                    .goals
                    .create_goal(&field("issue"), kind.as_str(), session)
                    .await?;
                Ok(format!(
                    "created goal {} ({}). Read {} and follow it: propose_interview, propose_facts and propose_plan \
                     each wait for the reader on the goal page; once the plan is approved the goal is ready.",
                    goal.slug,
                    goal.id,
                    skill("goal-setup")
                ))
            }
            "group_start" => {
                let status = self
                    .goals
                    .start_group_here(&field("goal"), n, kind.as_str(), session)
                    .await?;
                Ok(format!(
                    "started group {n}: work in its worktree (below), reading .anvil-goals/<slug>/brief.md there first, and \
                     follow {}.\n\n{status}",
                    skill("group-session")
                ))
            }
            "goal_end" => {
                let goal = self
                    .goals
                    .end(&field("goal"), &field("reason"), Some(session))
                    .await?;
                Ok(format!(
                    "ended: {} ({}); its groups not done are carried forward.",
                    goal.slug, goal.progress
                ))
            }
            "goal_continue" => {
                let (goal, brief) = self
                    .goals
                    .continue_here(&field("goal"), kind.as_str(), session)
                    .await?;
                Ok(format!(
                    "created goal {} ({}), continuing the old one. Read {} and follow it: propose_interview, \
                     propose_facts and propose_plan each wait for the reader; once the plan is approved the goal is \
                     ready. Its setup starts from:\n\n{brief}",
                    goal.slug,
                    goal.id,
                    skill("goal-setup")
                ))
            }
            _ => {
                self.goals
                    .adopt_group(session, &field("goal"), n, &field("pr"))
                    .await?;
                Ok(format!("adopted: group {n} is done by {}.", field("pr")))
            }
        }
    }
}

impl Mcp {
    /// The group tools answer at once (a verify waits for its command, finish_group for its tests and review):
    /// nothing waits on the reader.
    async fn call_group_tool(
        &self,
        name: &str,
        request: CallToolRequestParams,
        session: String,
    ) -> Result<CallToolResponse, McpError> {
        if !self
            .is_one_of(
                &session,
                &[
                    crate::local::terminals::GROUP,
                    crate::local::terminals::REPO,
                ],
            )
            .await
        {
            return Err(McpError::invalid_request(
                format!(
                    "{name} works only in a running group or repository session started by Anvil."
                ),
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
            "complete_step" => match self
                .goals
                .complete_step(&session, &field("id"), &field("evidence"), &field("ask"))
                .await
            {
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
            "record_plan" => self
                .goals
                .record_plan(&session, &field("plan"))
                .await
                .map(|()| "recorded: it shows on the goal page. Now complete_step each step.".to_owned()),
            "record_deviation" => self
                .goals
                .record_deviation(&session, &field("text"))
                .await
                .map(|()| "recorded.".to_owned()),
            "record_verdicts" => self
                .goals
                .record_verdicts(&session, &field("report"))
                .await
                .map(|()| {
                    "recorded. Fix every Confirmed and Partly finding, each with a test that fails without the fix, \
                     commit, then call finish_group again."
                        .to_owned()
                }),
            _ => match crate::local::goals::fix_round(&self.goals, &session).await {
                // A group session's work is done with its fix pushed; a repository session goes on.
                Ok(Some(t)) => {
                    if self
                        .terminals
                        .purpose_session(&session, crate::local::terminals::REPO)
                        .await
                        .is_none()
                    {
                        self.end_after_answer(&session);
                        Ok(format!("{t} Stop here: this session ends."))
                    } else {
                        Ok(format!("{t} Stop here."))
                    }
                }
                Err(e) => Err(e),
                Ok(None) => {
                let finished =
                    crate::local::goals::finish_group(
                        &self.goals,
                        &self.pr,
                        &session,
                        &field("notes"),
                    )
                        .await;
                match finished {
                    Ok(t) if t.starts_with("finished") => self.close_finished(&session, &t).await,
                    other => other,
                }
                }
            },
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

    /// A review session's report: recorded, and the session ended a moment later.
    async fn record_review(
        &self,
        args: &serde_json::Value,
        session: &str,
    ) -> Result<String, AppError> {
        if !self
            .is_one_of(session, &[crate::local::terminals::REVIEW])
            .await
        {
            return Err(AppError::Precondition(
                "record_review works only in a review session started by Anvil.".into(),
            ));
        }
        self.goals
            .record_review(session, args["output"].clone(), args["facts"].clone())
            .await?;
        self.end_after_answer(session);
        Ok("recorded: the group's session answers your findings. Stop here: Anvil ends this session.".into())
    }

    /// A verifier's tools, refused in any other session.
    async fn call_verify_tool(
        &self,
        name: &str,
        args: &serde_json::Value,
        session: &str,
    ) -> Result<String, AppError> {
        if !self
            .is_one_of(session, &[crate::local::terminals::VERIFY])
            .await
        {
            return Err(AppError::Precondition(format!(
                "{name} works only in a verifier session started by Anvil."
            )));
        }
        match name {
            "verify_status" => {
                crate::local::goals::verify_status(&self.goals, &self.pr, session).await
            }
            "record_fact" => self
                .goals
                .record_fact(session, args)
                .await
                .map(|()| "recorded.".to_owned()),
            _ => {
                let done = self.goals.conclude(session).await?;
                if done.forward {
                    return self.forward(session, &done.goal, done.n).await;
                }
                self.backward(session, done).await
            }
        }
    }

    /// Ends `session` (closed) a moment from now, so the tool's answer reaches it first.
    fn end_after_answer(&self, session: &str) {
        let (terminals, id) = (self.terminals.clone(), session.to_owned());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if let Err(e) = terminals.end(&id, "closed").await {
                eprintln!("anvil: ending session {id} after its last answer failed: {e:?}");
            }
        });
    }

    /// Backward: the round failed. The goal's last group stays closed; its session is resumed (same conversation and
    /// worktree) and handed the failures through the inbox, where the reader sees them too: it fixes them and its
    /// finish_group pushes the fix and starts the next round. The verifier session ends.
    async fn backward(
        &self,
        session: &str,
        done: crate::local::goals::Concluded,
    ) -> Result<String, AppError> {
        // Reading the goal first marks a merged PR's group done and drops a closed PR's number.
        let got = self.goals.get(&done.goal).await?;
        let (title, cwd) = got
            .goal
            .as_option()
            .map(|g| (g.title.clone(), g.cwd.clone()))
            .unwrap_or_default();
        let failed = done
            .failures
            .iter()
            .map(|f| format!("- {f}"))
            .collect::<Vec<_>>()
            .join("\n");
        if let Some(why) = &done.held {
            let message = crate::local::inbox::Message {
                actor: crate::local::ledger::Actor::Session(session.to_owned()),
                body: format!(
                    "Verifier round {} rejected **{title}**, and the loop stops: {why}. No session starts. What \
                     should happen next: hand the failures to the last group's session with your guidance, change the \
                     goal's facts, or take the work over?\n\n## What failed\n\n{failed}",
                    done.n
                ),
                tags: vec![],
                questions: vec![],
            };
            self.inbox
                .start_thread(&cwd, &format!("Verifier stopped: {title}"), message)
                .await?;
            self.end_after_answer(session);
            return Ok(format!(
                "rejected: round {} ends and the loop stops ({why}); the reader decides what happens next. Stop \
                 here: this session ends. What failed:\n\n{failed}",
                done.n
            ));
        }
        let fixer = self.goals.fixer(&done.goal).await;
        let resumed = match &fixer {
            Ok(f) => self.resumed(&f.session).await,
            Err(_) => Ok(()),
        };
        let (body, tags, said) = match (fixer, resumed) {
            (Ok(f), Err(e)) => {
                let why = message_of(e);
                (
                    format!(
                        "Verifier round {} rejected **{title}**. Group {}'s session fixes it, but did not resume: \
                         {why}. Resume it from the goal page; these failures are its brief.\n\n## What \
                         failed\n\n{failed}",
                        done.n, f.n
                    ),
                    vec![],
                    format!(
                        "Group {}'s session did not resume to fix it ({why}); the reader is told.",
                        f.n
                    ),
                )
            }
            (Ok(f), Ok(())) => (
                format!(
                    "Verifier round {} rejected **{title}**. Group {} stays closed; its session fixes the failures \
                     below in the same worktree: fix each at its cause, commit, then call finish_group. Anvil pushes \
                     the fix and starts the next verifier round, with no review and no CI wait.\n\n## What \
                     failed\n\n{failed}",
                    done.n, f.n
                ),
                vec![f.session],
                format!("Anvil handed group {}'s session the failures to fix.", f.n),
            ),
            (Err(e), _) => {
                let why = message_of(e);
                (
                    format!(
                        "Verifier round {} rejected **{title}**, and no session fixes it: {why}\n\n## What \
                         failed\n\n{failed}",
                        done.n
                    ),
                    vec![],
                    format!("No session fixes it ({why}); the reader is told."),
                )
            }
        };
        let message = crate::local::inbox::Message {
            actor: crate::local::ledger::Actor::Session(session.to_owned()),
            body,
            tags,
            questions: vec![],
        };
        self.inbox
            .start_thread(
                &cwd,
                &format!("Verifier round {} rejected: {title}", done.n),
                message,
            )
            .await?;
        self.end_after_answer(session);
        Ok(format!(
            "rejected: round {} ends. {said} Stop here: this session ends. What failed:\n\n{failed}",
            done.n
        ))
    }

    /// The fixing group's session runs: resumed when it ended (a repository session driving the group still runs).
    async fn resumed(&self, id: &str) -> Result<(), AppError> {
        if self.terminals.agent_session(id).await.is_some() {
            return Ok(());
        }
        self.terminals.resume_purpose(id).await
    }

    /// Forward: a round every fact passed. The goal's PR loses `WIP:`, an inbox item tells the reader it is ready to
    /// merge (or why the PR could not be updated), and the verifier session ends.
    async fn forward(&self, session: &str, goal: &str, n: i64) -> Result<String, AppError> {
        let got = self.goals.get(goal).await?;
        let title = got
            .goal
            .as_option()
            .map(|g| g.title.clone())
            .unwrap_or_default();
        let (body, said) = match self.goals.ready_pr(goal).await {
            Ok(Some(url)) => (
                format!("The verifier approved every fact of **{title}** (round {n}), with CI green: {url} is \
                         ready to merge."),
                "Anvil took WIP: off the goal's pull request and told the reader it is ready to merge.".to_owned(),
            ),
            Ok(None) => (
                format!("The verifier approved every fact of **{title}** (round {n}). The goal has no pull request \
                         on Forgejo: its branch is ready."),
                "The goal has no pull request; Anvil told the reader its branch is ready.".to_owned(),
            ),
            Err(e) => {
                let why = message_of(e);
                (
                    format!("The verifier approved every fact of **{title}** (round {n}), but Anvil could not take \
                             WIP: off its pull request: {why}"),
                    format!("Anvil could not update the pull request ({why}); the reader is told."),
                )
            }
        };
        // The verifier's own conclusion: it is the author (an Anvil message would show as the reader's).
        let message = crate::local::inbox::Message {
            actor: crate::local::ledger::Actor::Session(session.to_owned()),
            body,
            tags: vec![],
            questions: vec![],
        };
        let cwd = got
            .goal
            .as_option()
            .map(|g| g.cwd.clone())
            .unwrap_or_default();
        self.inbox
            .start_thread(&cwd, &format!("Ready to merge: {title}"), message)
            .await?;
        self.end_after_answer(session);
        Ok(format!(
            "approved: round {n} ends; every fact holds. {said} Stop here: this session ends."
        ))
    }

    /// A finish that passed closes its group at once, as the reader's Close did: Anvil pushes the branch and opens or
    /// updates the goal's pull request. The goal's next group then starts in this same session, worktree and branch:
    /// the session is the goal's. With no group left, a group session ends; a repository session goes on. A Close that
    /// refuses (a commit by another author, say) is the session's to fix.
    async fn close_finished(&self, session: &str, finished: &str) -> Result<String, AppError> {
        let status = self.goals.group_status(session).await?;
        let goal = status["goal"].as_str().unwrap_or_default().to_owned();
        let n = status["group"].as_i64().unwrap_or_default();
        let verifier = match self.goals.close_group(session).await {
            Ok(note) if note.is_empty() => note,
            Ok(note) => format!(" {note}"),
            Err(e) => {
                let why = match e {
                    AppError::Invalid(m) | AppError::Precondition(m) => m,
                    e => return Err(e),
                };
                return Err(AppError::Precondition(format!(
                    "finish_group passed, but the group's Close refused: {why}\nFix it, then call group_close (a group \
                     session: the reader's Close)."
                )));
            }
        };
        let (summary, _) = finished.split_once(". Stop here").unwrap_or((finished, ""));
        let closed = format!(
            "{summary}, and group {n} is closed: Anvil pushed its branch and opened or updated the goal's pull request."
        );
        let driver = match self
            .terminals
            .purpose_session(session, crate::local::terminals::REPO)
            .await
        {
            Some((kind, _)) => Some((kind, true)),
            None => self
                .terminals
                .purpose_session(session, crate::local::terminals::GROUP)
                .await
                .map(|(kind, _)| (kind, false)),
        };
        let next = self
            .goals
            .get(&goal)
            .await?
            .groups
            .iter()
            .any(|g| i64::from(g.n) == n + 1 && g.state == "not_started");
        if next && let Some((kind, _)) = driver {
            return match self
                .goals
                .start_group_here(&goal, n + 1, kind.as_str(), session)
                .await
            {
                Ok(status) => Ok(format!(
                    "{closed}\n\nGroup {} has started in this session, worktree and branch: read \
                     .anvil-goals/<slug>/brief.md again (it is group {}'s now), call record_plan, then complete_step each \
                     step and finish_group, as before.\n\n{status}",
                    n + 1,
                    n + 1
                )),
                Err(e) => Ok(format!(
                    "{closed}\n\nGroup {} did not start: {e:?}. Stop here: the reader starts it from the goal page.",
                    n + 1
                )),
            };
        }
        if matches!(driver, Some((_, true))) {
            return Ok(format!(
                "{closed} That was the goal's last group: stop here.{verifier}"
            ));
        }
        self.end_after_answer(session);
        Ok(format!(
            "{closed} That was the goal's last group: your work is done, and this session ends.{verifier}"
        ))
    }
}

/// An error's words for an answer that goes on after it.
fn message_of(e: AppError) -> String {
    match e {
        AppError::Invalid(m) | AppError::Precondition(m) | AppError::Host(m, _) => m,
        AppError::Db(d) => d.to_string(),
    }
}

fn actor_of(session: &str) -> Actor {
    Actor::Session(session.to_owned())
}

impl Mcp {
    /// `issue_set_lane`, and `issue_create`'s lane: the lane by its name in the issue's itsaplan project, and the
    /// priority; a field left out keeps the issue's.
    async fn lane_by_name(
        &self,
        actor: Actor,
        id: &str,
        args: &serde_json::Value,
    ) -> Result<String, AppError> {
        let issue = self
            .issues
            .get(id)
            .await?
            .issue
            .into_option()
            .unwrap_or_default();
        if issue.itsaplan_project.is_empty() {
            return Err(AppError::Precondition(
                "This issue's repository isn't linked to an itsaplan project: it has no lane."
                    .into(),
            ));
        }
        let initiative = match args["lane"].as_str().map(str::trim) {
            None => issue.itsaplan_lane_id,
            Some("") => 0,
            Some(name) => {
                self.itsaplan
                    .initiative_named(&issue.itsaplan_project, name)
                    .await?
            }
        };
        let priority = args["priority"]
            .as_str()
            .map_or(issue.itsaplan_priority.clone(), |p| p.trim().to_owned());
        let set = self
            .issues
            .set_lane(actor, id, initiative, &priority)
            .await?;
        let lane = if set.itsaplan_lane.is_empty() {
            "none"
        } else {
            &set.itsaplan_lane
        };
        let priority = if set.itsaplan_priority.is_empty() {
            "none"
        } else {
            &set.itsaplan_priority
        };
        Ok(if set.itsaplan_key.is_empty() {
            format!("Lane {lane}, priority {priority}: kept for its filing.")
        } else {
            format!(
                "Lane {lane}, priority {priority}: set on {}.",
                set.itsaplan_key
            )
        })
    }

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
        if name.starts_with("inbox_") {
            return self.inbox_tool(name, args, session, &cwd).await;
        }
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
                // A correction that adds work names the group its steps join: without a step, a group may close
                // without doing it (bug: group 5 closed without correction ea10d703's view).
                let steps: Vec<(String, Option<String>)> = args["steps"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|s| {
                                let verify = s["verify"]
                                    .as_str()
                                    .map(str::trim)
                                    .filter(|v| !v.is_empty());
                                (
                                    s["text"].as_str().unwrap_or_default().trim().to_owned(),
                                    verify.map(str::to_owned),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let group = args["group"].as_i64();
                if !steps.is_empty() {
                    if field("type") != "correction" {
                        return Err(AppError::Invalid(
                            "Only a correction adds steps to a group.".into(),
                        ));
                    }
                    if group.is_none() {
                        return Err(AppError::Invalid(
                            "Name the group the steps join (`group`).".into(),
                        ));
                    }
                    if steps.iter().any(|(t, _)| t.is_empty()) {
                        return Err(AppError::Invalid("Every step needs its text.".into()));
                    }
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
                let mut created = format!("created: issue {} ({}, open).", i.id, i.r#type);
                if args.get("lane").is_some() || args.get("priority").is_some() {
                    match self.lane_by_name(actor_of(session), &i.id, args).await {
                        Ok(set) => created += &format!(" {set}"),
                        Err(e) => {
                            return Err(AppError::Precondition(format!(
                                "{created} Its lane wasn't set: {}",
                                message_of(e)
                            )));
                        }
                    }
                }
                let Some(n) = group.filter(|_| !steps.is_empty()) else {
                    return Ok(created);
                };
                match self
                    .goals
                    .add_steps(session, &i.goal_id, n, &i.id, steps)
                    .await
                {
                    Ok(ids) => Ok(format!(
                        "{created} Group {n} has new steps {}: its finish waits for them.",
                        ids.join(", ")
                    )),
                    Err(e) => Err(AppError::Precondition(format!(
                        "{created} Its steps weren't added: {}",
                        message_of(e)
                    ))),
                }
            }
            "issue_set_lane" => {
                let id = self.resolve_issue(&field("id")).await?;
                self.lane_by_name(actor, &id, args).await
            }
            "issue_comment" => {
                let id = self.resolve_issue(&field("id")).await?;
                self.issues.comment(actor, &id, &field("body")).await?;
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
                let id = self.resolve_issue(&field("id")).await?;
                let i = self
                    .issues
                    .set_state(actor, &id, &to, &field("reason"), evidence)
                    .await?;
                let done = format!("{}: issue {}.", i.state, i.id);
                if i.state != "closed" || i.itsaplan_key.is_empty() {
                    return Ok(done);
                }
                // An agent's close moves nothing in itsaplan by itself: the reader approves the move, as any
                // propose_itsaplan write. The tool doesn't wait for them.
                let ask = async {
                    let column = self.itsaplan.completed_column(i.itsaplan_id).await?;
                    self.itsaplan
                        .ask(crate::itsaplan::Ask {
                            action: "move".into(),
                            issue: i.itsaplan_key.clone(),
                            column,
                            ..Default::default()
                        })
                        .await
                };
                Ok(match ask.await {
                    Ok(write) => {
                        let (title, _) = write.shown();
                        let (issues, proposal) = (self.issues.clone(), write.proposal(session));
                        let (id, note) = (
                            i.id.clone(),
                            format!(
                                "Not moved in itsaplan: \"{title}\" was withdrawn or replaced before you decided. \
                                 Move it there by hand, or reopen and close the issue here."
                            ),
                        );
                        tokio::spawn(async move {
                            // The session's one proposal slot can be taken by a later write: say so on the issue.
                            if let Answer::Cancelled = issues.put(proposal).await
                                && let Err(e) =
                                    issues.comment(Actor::System("itsaplan"), &id, &note).await
                            {
                                eprintln!("anvil: noting a withdrawn itsaplan move failed: {e:?}");
                            }
                        });
                        format!("{done} \"{title}\" in itsaplan waits for the reader's approval.")
                    }
                    Err(
                        AppError::Invalid(m) | AppError::Precondition(m) | AppError::Host(m, _),
                    ) => {
                        format!("{done} Its move in itsaplan couldn't be proposed: {m}")
                    }
                    Err(e) => return Err(e),
                })
            }
            "pr_comment" => {
                let body = field("body");
                if body.trim().is_empty() {
                    return Err(AppError::Invalid("The comment is empty.".into()));
                }
                // The goal this session builds (a group) or verifies, and that goal's PR.
                let found: Option<(String, i64)> = sqlx::query_as(
                    "SELECT g.cwd, gg.pr_number FROM goals g JOIN goal_groups gg ON gg.goal_id = g.id \
                     WHERE gg.pr_number IS NOT NULL AND g.id IN (SELECT goal_id FROM goal_groups WHERE session_id = ?1 \
                     UNION SELECT goal_id FROM verify_rounds WHERE session_id = ?1) ORDER BY gg.n DESC LIMIT 1",
                )
                .bind(session)
                .fetch_optional(&self.pool)
                .await?;
                let Some((cwd, number)) = found else {
                    return Err(AppError::Precondition(
                        "This session works on no goal with a pull request yet.".into(),
                    ));
                };
                let repo = crate::local::issues::repo_of(&self.pool, &cwd).await;
                let forgejo = crate::review::pr::client(&self.pool).await?;
                crate::forgejo::host::write_pull(
                    &forgejo,
                    &repo,
                    number as u64,
                    crate::forgejo::host::PrWrite::Comment(body),
                )
                .await
                .map_err(|e| AppError::Precondition(format!("Forgejo refused the comment: {e}")))?;
                Ok(format!("commented on {repo}#{number}."))
            }
            "issue_link_pr" => {
                let id = self.resolve_issue(&field("id")).await?;
                self.issues.link_url(actor, &id, &field("url")).await?;
                Ok("linked.".into())
            }
            "issue_history" => {
                let id = self.resolve_issue(&field("id")).await?;
                Ok(self.issues.get(&id).await?.markdown)
            }
            "timings" => {
                let id = self.resolve_issue(&field("id")).await?;
                let s = self
                    .issues
                    .get(&id)
                    .await?
                    .stats
                    .into_option()
                    .unwrap_or_default();
                let stats = |s: &crate::proto::anvil::v1::Stats| {
                    json!({
                        "timeline": s.timeline.iter().map(|t| json!({ "state": t.state, "started_ms": t.started_ms, "ended_ms": t.ended_ms })).collect::<Vec<_>>(),
                        "totals": s.totals.iter().map(|t| json!({ "state": t.state, "ms": t.ms })).collect::<Vec<_>>(),
                        "lead_ms": s.lead_ms,
                        "cycle_ms": s.cycle_ms,
                    })
                };
                let mut out = stats(&s);
                out["issue"] = json!(id);
                let goals: Vec<(String, i64)> = sqlx::query_as(
                    "SELECT id, created_ms FROM goals WHERE issue_id = ? ORDER BY created_ms",
                )
                .bind(&id)
                .fetch_all(&self.pool)
                .await?;
                let mut listed = vec![];
                for (goal, created) in goals {
                    let now = crate::local::spans::now_ms();
                    let g = crate::local::issues::stats_proto(
                        crate::local::spans::goal_stats(&self.pool, &goal, created, now).await?,
                    );
                    let mut one = stats(&g);
                    one["goal"] = json!(goal);
                    one["spans"] = json!(crate::local::spans::of_goal(&self.pool, &goal).await?);
                    listed.push(one);
                }
                out["goals"] = json!(listed);
                Ok(out.to_string())
            }
            "issue_list" => {
                let all = self.issues.list().await?;
                // This repository: the session's and each issue's folder, as their main checkout (a worktree is its
                // repository's); a folder that is no checkout stands for itself.
                let repo = |dir: String| async move {
                    crate::local::main_checkout(&dir).await.unwrap_or(dir)
                };
                let here = repo(cwd.clone()).await;
                let mut repos = std::collections::HashMap::<String, String>::new();
                let (lane, state, kind, goal) =
                    (field("lane"), field("state"), field("type"), field("goal"));
                let filed = args["filed"].as_bool();
                // A wrong value is refused, not answered with "no issue": the agent would take that as the answer.
                if !state.is_empty() && anvil_core::local::issue::State::parse(&state).is_none() {
                    return Err(AppError::Invalid(format!(
                        "No state {state}: open, in_progress, closed or parked."
                    )));
                }
                if !kind.is_empty() && anvil_core::local::issue::Type::parse(&kind).is_none() {
                    let all: Vec<&str> = anvil_core::local::issue::Type::ALL
                        .iter()
                        .map(|t| t.as_str())
                        .collect();
                    return Err(AppError::Invalid(format!(
                        "No type {kind}: {}.",
                        all.join(", ")
                    )));
                }
                let mut lines = vec![];
                for i in &all {
                    let matches = (lane.is_empty() || i.itsaplan_lane.eq_ignore_ascii_case(&lane))
                        && (state.is_empty() || i.state == state)
                        && (kind.is_empty() || i.r#type == kind)
                        && filed.is_none_or(|f| f == (i.progress == "filed"))
                        && (goal.is_empty()
                            || (!i.goal_id.is_empty() && i.goal_id.starts_with(&goal)));
                    if !matches {
                        continue;
                    }
                    if !repos.contains_key(&i.cwd) {
                        repos.insert(i.cwd.clone(), repo(i.cwd.clone()).await);
                    }
                    if repos[&i.cwd] == here {
                        lines.push(issue_line(i));
                    }
                }
                Ok(if lines.is_empty() {
                    "No issue in this repository matches.".into()
                } else {
                    lines.join("\n")
                })
            }
            "issue_find" => {
                let query = field("query");
                if query.trim().is_empty() {
                    return Err(AppError::Invalid(
                        "issue_find needs a query: an id prefix, a key or title words.".into(),
                    ));
                }
                let all = self.issues.list().await?;
                let found = find_issues(&all, &query);
                if found.is_empty() {
                    return Ok(format!("No issue matches {query:?}."));
                }
                Ok(found
                    .iter()
                    .map(|i| issue_line(i))
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "code_search" => {
                let query = field("query");
                if query.is_empty() {
                    return Err(AppError::Invalid("code_search needs a query.".into()));
                }
                // A relative folder is the session's; only a Git repository's top level is ever indexed.
                let folder = Path::new(&cwd).join(field("repository"));
                let root = crate::local::top_level(&folder.to_string_lossy()).await?;
                let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 100) as u32;
                let hits = self
                    .code_index
                    .search(Path::new(&root), &query, limit)
                    .await?;
                if hits.is_empty() {
                    return Ok(format!("none: nothing in {root} matches {query}."));
                }
                Ok(hits
                    .iter()
                    .map(|h| format!("{}:{}: {}", h.path, h.line, h.snippet))
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "goal_status" => {
                let all = self.goals.list().await?;
                let (goal, issue) = (field("goal"), field("issue"));
                let id = if !goal.is_empty() {
                    goal
                } else if !issue.is_empty() {
                    let issue = self.resolve_issue(&issue).await?;
                    let of_issue = || all.iter().filter(|g| g.issue_id == issue);
                    let Some(g) = of_issue().find(|g| live(g)).or_else(|| of_issue().next()) else {
                        return Err(AppError::Invalid(format!("Issue {issue} has no goal.")));
                    };
                    g.id.clone()
                } else {
                    let lines: String = all.iter().filter(|g| live(g)).map(goal_line).collect();
                    return Ok(if lines.is_empty() {
                        "No goal is running.\n".into()
                    } else {
                        lines
                    });
                };
                let got = self.goals.get(&id).await?;
                let inbox = self.inbox.watch().borrow().clone();
                let thread = waiting_thread(&got, &inbox.threads);
                Ok(goal_status(&got, &self.goals.waiting(&id), thread))
            }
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
                let wait = args["wait"].as_bool().unwrap_or(false);
                let msg = GetChecks { repo, number, sha };
                let (got, gave_up) = crate::review::pr::wait_checks(&self.pr, msg, wait).await?;
                let mut out = format!("{gave_up}head {}: {}\n", got.head_sha, got.summary);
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
                // A log not split into steps yet (a live job, an older attempt) is answered whole.
                if let Some(n) = step
                    && !got.steps.is_empty()
                {
                    return Ok(got
                        .steps
                        .iter()
                        .filter(|s| u64::from(s.number) == n)
                        .map(|s| format!("## step {}\n\n{}\n", s.number, s.text))
                        .collect());
                }
                let whole = if got.steps.is_empty() {
                    got.text
                } else {
                    got.steps
                        .iter()
                        .map(|s| format!("## step {}\n\n{}\n", s.number, s.text))
                        .collect()
                };
                let failing = anvil_core::ci::markdown(&anvil_core::ci::failures(&whole));
                if args["full"].as_bool().unwrap_or(false) {
                    return Ok(format!("{failing}\n## The whole log\n\n{whole}"));
                }
                let lines: Vec<&str> = whole.lines().collect();
                let tail = lines[lines.len().saturating_sub(LOG_TAIL)..].join("\n");
                Ok(format!(
                    "{failing}\n## The log's last {LOG_TAIL} lines (of {}; `full` for all)\n\n{tail}\n",
                    lines.len()
                ))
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
        match args["ref"].as_str().map(str::trim).unwrap_or_default() {
            "" => {}
            sha if sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) => {
                return Ok((repo, 0, sha.to_owned()));
            }
            branch => {
                let forgejo = crate::review::pr::client(&self.pool).await?;
                let head = crate::forgejo::host::branch_head(&forgejo, &repo, branch)
                    .await
                    .map_err(|e| {
                        AppError::Precondition(format!("Reading {branch} on Forgejo: {e:?}"))
                    })?;
                return Ok((repo, 0, head));
            }
        }
        let head = crate::local::git(cwd, &["rev-parse", "HEAD"]).await?;
        Ok((repo, 0, String::from_utf8_lossy(&head).trim().to_owned()))
    }
}

/// The lines of a job's log `job_log` gives after its failing tests, unless asked for all of it.
const LOG_TAIL: usize = 200;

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

fn live(g: &crate::proto::anvil::v1::Goal) -> bool {
    !matches!(g.progress.as_str(), "done" | "ended")
}

fn goal_line(g: &crate::proto::anvil::v1::Goal) -> String {
    format!("goal {} ({}): {}: {}\n", g.id, g.slug, g.progress, g.title)
}

/// A goal for the agent: its line and issue, a line per group, then the one thing it waits on.
/// The inbox thread a goal waits on: one waiting for an answer whose last session message is one of the goal's
/// sessions' (setup, a group, a verifier round), and that is still open for the goal: a choice question unanswered,
/// a message held, or nobody else (the reader, another session) has written since the goal's first message in it.
/// An agent's thank-you after the answer doesn't hold the goal.
pub(crate) fn waiting_thread<'a>(
    got: &crate::proto::anvil::v1::GetGoalResponse,
    threads: &'a [crate::proto::anvil::v1::InboxThread],
) -> Option<&'a crate::proto::anvil::v1::InboxThread> {
    let g = got.goal.as_option()?;
    let ours = |id: &str| {
        !id.is_empty()
            && (g.session_id == id
                || got.groups.iter().any(|x| x.session_id == id)
                || got.verify_rounds.iter().any(|x| x.session_id == id))
    };
    threads.iter().find(|t| {
        let ms = &t.messages;
        let open = ms
            .iter()
            .any(|m| m.held || m.questions.iter().any(|q| q.answer.is_empty()));
        let answered = ms
            .iter()
            .skip_while(|m| !ours(&m.session_id))
            .any(|m| !ours(&m.session_id));
        t.waiting
            && (open || !answered)
            && ms
                .iter()
                .rev()
                .find(|m| !m.session_id.is_empty())
                .is_some_and(|m| ours(&m.session_id))
    })
}

fn goal_status(
    got: &crate::proto::anvil::v1::GetGoalResponse,
    waiting: &[String],
    thread: Option<&crate::proto::anvil::v1::InboxThread>,
) -> String {
    let Some(g) = got.goal.as_option() else {
        return "No such goal.\n".into();
    };
    let mut out = goal_line(g);
    if !g.issue_id.is_empty() {
        out += &format!("issue {}: {}\n", g.issue_id, g.issue_title);
    }
    let mut next = None;
    // The goal's PR waits on the reader once no group is left to run: its last close took `WIP:` off.
    let left = got
        .groups
        .iter()
        .any(|g| matches!(g.state.as_str(), "not_started" | "running"));
    for gr in &got.groups {
        out += &format!("group {} \"{}\": {}", gr.n, gr.title, gr.state);
        for (label, v) in [
            ("session", &gr.session_id),
            ("branch", &gr.branch),
            ("PR", &gr.pr_url),
        ] {
            if !v.is_empty() {
                out += &format!("; {label} {v}");
            }
        }
        let open = gr.steps.iter().find(|s| s.done_ms == 0);
        if !gr.steps.is_empty() {
            let done = gr.steps.iter().filter(|s| s.done_ms > 0).count();
            out += &format!("; steps {done}/{} done", gr.steps.len());
        }
        out.push('\n');
        next = next.or(match (gr.state.as_str(), open) {
            ("not_started", _) => Some(format!("group {} to start", gr.n)),
            ("running", _) if gr.steps.is_empty() => {
                Some(format!("group {}'s session: its plan", gr.n))
            }
            ("running", Some(s)) => Some(format!(
                "group {}'s session: step {} {}",
                gr.n, s.id, s.text
            )),
            ("running", None) => Some(format!("the reader to close group {}", gr.n)),
            // Closed without a PR (no commits, or not on Forgejo): only the reader's Group done ends it.
            // Closed without an open PR (no commits, not on Forgejo, or its PR closed unmerged): only the reader's
            // Group done ends it.
            ("closed", _) if !gr.pr_open => {
                Some(format!("the reader's Group done for group {}", gr.n))
            }
            ("closed", _) if !left => Some(format!(
                "the reader's approval and merge of the goal's PR: {}",
                gr.pr_url
            )),
            _ => None,
        });
    }
    let waits = match (waiting.first(), g.progress.as_str(), thread) {
        (Some(kind), _, _) => format!("the reader's decision on the {kind}"),
        (None, _, Some(t)) => format!("an answer in inbox thread {} \"{}\"", t.id, t.subject),
        (None, "setup", None) => "its setup session".into(),
        (None, "done", None) => "nothing: done".into(),
        (None, "ended", None) => format!("nothing: ended ({})", g.ended_reason),
        (None, _, None) => next.unwrap_or_else(|| "nothing".into()),
    };
    out + &format!("waits on: {waits}\n")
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

impl Mcp {
    /// `goal_covers`: each named issue resolved, then recorded on the goal this session drives.
    /// `decide`: the point of contact that answers everything decides a waiting proposal in the reader's place,
    /// recorded as its own decision. Only that session, only for its repository, never its own proposal.
    /// The folder of `session` when it is the point of contact that answers everything (Settings › Terminals);
    /// refused otherwise.
    async fn contact_cwd(&self, session: &str) -> Result<String, AppError> {
        let refused = || {
            AppError::Precondition(
                "Only the point of contact that answers everything decides in the reader's place (Settings › \
                 Terminals); the reader decides on the goal page."
                    .into(),
            )
        };
        let Some(c) = crate::actors::contact(&self.pool).await? else {
            return Err(refused());
        };
        let me = self.terminals.agent_session(session).await;
        let Some((_, _, cwd)) = me.filter(|(purpose, kind, _)| {
            c.decides && purpose == crate::local::terminals::REPO && *kind == c.kind
        }) else {
            return Err(refused());
        };
        Ok(cwd)
    }

    /// The proposal waiting in session `target`, for the point of contact `session` running in `cwd`: never its own,
    /// never another repository's.
    async fn contact_proposal(
        &self,
        session: &str,
        cwd: &str,
        target: &str,
    ) -> Result<crate::proto::anvil::v1::Proposal, AppError> {
        if target == session {
            return Err(AppError::Invalid(
                "Your own proposal waits for the reader: you don't decide it.".into(),
            ));
        }
        let proposal = self
            .issues
            .watch()
            .borrow()
            .proposals
            .iter()
            .find(|p| p.session_id == target)
            .cloned();
        let Some(p) = proposal else {
            return Err(AppError::Invalid(format!(
                "No proposal waits in session {target}: inbox_read lists what waits."
            )));
        };
        let repo = crate::local::main_checkout(cwd).await?;
        let theirs = self
            .terminals
            .watch()
            .borrow()
            .sessions
            .iter()
            .find(|s| s.id == target)
            .map(|s| s.cwd.clone())
            .unwrap_or_default();
        let theirs = crate::local::main_checkout(&theirs)
            .await
            .unwrap_or_default();
        if !crate::local::terminals::same_folder(&theirs, &repo) {
            return Err(AppError::Invalid(
                "That proposal is another repository's: its own point of contact decides it."
                    .into(),
            ));
        }
        Ok(p)
    }

    /// The point of contact ticks a group's next verify step in the reader's place (`tick_step`): its own
    /// repository's goals only. Recorded by the goals actor, then said in the repository's Orchestration thread.
    async fn contact_tick(
        &self,
        args: &serde_json::Value,
        session: &str,
    ) -> Result<String, AppError> {
        let cwd = self.contact_cwd(session).await?;
        let arg = |k: &str| args[k].as_str().unwrap_or_default().trim().to_owned();
        let (goal, step, command, reason) =
            (arg("goal"), arg("step"), arg("command"), arg("reason"));
        let got = self.goals.get(&goal).await?;
        let theirs = got
            .goal
            .as_option()
            .map(|g| g.cwd.clone())
            .unwrap_or_default();
        let repo = crate::local::main_checkout(&cwd).await?;
        if !crate::local::terminals::same_folder(&theirs, &repo) {
            return Err(AppError::Invalid(
                "That goal is another repository's: its own point of contact ticks its steps."
                    .into(),
            ));
        }
        if let Some(group) = self
            .goals
            .contact_tick(&goal, &step, session, &command, &reason)
            .await?
        {
            self.notify.ticked(&group, &step, true);
        }
        let title = got
            .goal
            .as_option()
            .map(|g| g.title.clone())
            .unwrap_or_default();
        let body = format!(
            "Step {step} of goal {goal} ({title}) ticked by the point of contact (session {session}) instead of its \
             verify, after it ran `{command}`: {reason}"
        );
        self.post_orchestration(&repo, body).await;
        Ok(format!(
            "ticked: step {step}, recorded as your decision with `{command}` and your reason."
        ))
    }

    /// The point of contact merges a running queued item's PR (`merge_pr`), once `merge::check` lets it through: its own
    /// repository's only. Said in the Orchestration thread.
    async fn contact_merge(
        &self,
        args: &serde_json::Value,
        session: &str,
    ) -> Result<String, AppError> {
        let cwd = self.contact_cwd(session).await?;
        let reason = args["reason"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();
        if reason.is_empty() {
            return Err(AppError::Invalid("Say why it is ready in `reason`.".into()));
        }
        let issue = self
            .resolve_issue(args["issue"].as_str().unwrap_or_default())
            .await?;
        let ready = crate::local::merge::check(&self.pool, &self.goals, &self.pr, &issue).await?;
        let repo = crate::local::main_checkout(&cwd).await?;
        if !crate::local::terminals::same_folder(&ready.target.cwd, &repo) {
            return Err(AppError::Invalid(
                "That item is another repository's: its own point of contact merges it.".into(),
            ));
        }
        let after = crate::local::merge::merge(&self.pr, &ready).await?;
        if after.state != "merged" {
            return Err(AppError::Precondition(format!(
                "Forgejo did not merge #{}: it is {}.",
                ready.target.number, after.state
            )));
        }
        let body = format!(
            "Merged #{} ({}) at {} for goal {}, by the point of contact (session {session}): {reason}",
            ready.target.number,
            ready.target.pr_url,
            &ready.head[..ready.head.len().min(10)],
            ready.target.goal_id
        );
        self.post_orchestration(&repo, body).await;
        // Merged already: a failure to record it is logged, not returned (the merge isn't undone).
        if let Err(e) = self
            .goals
            .contact_merged(
                &ready.target.goal_id,
                session,
                ready.target.number,
                &ready.head,
                &reason,
            )
            .await
        {
            eprintln!("anvil: recording the contact's merge failed: {e:?}");
        }
        Ok(format!(
            "merged: #{} at its checked head, said in the Orchestration thread.",
            ready.target.number
        ))
    }

    /// Writes in the repository's open Orchestration thread, or starts it. The tick is already recorded: a failure
    /// here is logged, not returned.
    async fn post_orchestration(&self, repo: &str, body: String) {
        const SUBJECT: &str = "Orchestration";
        let message = crate::local::inbox::Message {
            actor: Actor::System("anvil"),
            body,
            tags: vec![],
            questions: vec![],
        };
        let thread = self
            .inbox
            .watch()
            .borrow()
            .threads
            .iter()
            .find(|t| {
                t.subject == SUBJECT
                    && !t.closed
                    && crate::local::terminals::same_folder(&t.repo, repo)
            })
            .map(|t| t.id.clone());
        let sent = match thread {
            Some(id) => self.inbox.send(&id, message).await,
            None => self.inbox.start_thread(repo, SUBJECT, message).await,
        };
        if let Err(e) = sent {
            eprintln!("anvil: posting to the Orchestration thread failed: {e:?}");
        }
    }

    async fn decide(&self, args: &serde_json::Value, session: &str) -> Result<String, AppError> {
        use crate::proto::anvil::v1::Decision;
        let cwd = self.contact_cwd(session).await?;
        if let Some(correction) = args["correction"].as_str().filter(|c| !c.trim().is_empty()) {
            if args["decision"].as_str() != Some("approve") {
                return Err(AppError::Invalid(
                    "A correction is accepted (approve) or left as it is.".into(),
                ));
            }
            let goal = args["goal"].as_str().unwrap_or_default().trim();
            let got = self.goals.get(goal).await?;
            let theirs = got
                .goal
                .as_option()
                .map(|g| g.cwd.clone())
                .unwrap_or_default();
            let mine = crate::local::main_checkout(&cwd).await?;
            if !crate::local::terminals::same_folder(&theirs, &mine) {
                return Err(AppError::Invalid(
                    "That goal is another repository's: its own point of contact decides it."
                        .into(),
                ));
            }
            self.goals
                .accept_correction(goal, correction.trim(), Actor::Session(session.to_owned()))
                .await?;
            return Ok(format!(
                "accepted: correction {} now words its fact for the verifier.",
                correction.trim()
            ));
        }
        let target = args["session"].as_str().unwrap_or_default().trim();
        let p = self.contact_proposal(session, &cwd, target).await?;
        let feedback = args["feedback"].as_str().unwrap_or_default().trim();
        let decision = match (args["decision"].as_str(), feedback.is_empty()) {
            (Some("approve"), true) => Decision::DECISION_APPROVE,
            (Some("approve"), false) => Decision::DECISION_APPROVE_WITH_FEEDBACK,
            (Some("revise"), false) => Decision::DECISION_DENY,
            (Some("revise"), true) => {
                return Err(AppError::Invalid(
                    "Say what to change in `feedback`.".into(),
                ));
            }
            _ => return Err(AppError::Invalid("`decision` is approve or revise.".into())),
        };
        let by = Actor::Session(session.to_owned());
        match p.kind.as_str() {
            "itsaplan" => Err(AppError::Invalid(
                "Writes to itsaplan stay the reader's.".into(),
            )),
            "issue" => {
                self.issues.decide(target, decision, feedback, by).await?;
                Ok(format!(
                    "decided: the issue proposal, {}.",
                    args["decision"]
                ))
            }
            kind => {
                let proposed: serde_json::Value = serde_json::from_str(&p.json).unwrap_or_default();
                let result = match kind {
                    "interview" => {
                        let given = args["answers"].as_array().cloned().unwrap_or_default();
                        let mut answers = vec![];
                        for q in proposed["questions"].as_array().into_iter().flatten() {
                            let id = q["id"].as_str().unwrap_or_default();
                            let a = given
                                .iter()
                                .find(|a| a["question"].as_str() == Some(id))
                                .and_then(|a| a["answer"].as_str())
                                .ok_or_else(|| {
                                    AppError::Invalid(format!("Answer question {id}."))
                                })?;
                            answers.push(
                                json!({ "questionId": id, "prompt": q["prompt"], "selected": [],
                                                 "answer": a, "note": "" }),
                            );
                        }
                        json!({ "answers": answers }).to_string()
                    }
                    "facts" => {
                        let ok = decision != Decision::DECISION_DENY;
                        let facts: Vec<serde_json::Value> = proposed["facts"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|f| json!({ "id": f["id"], "text": f["text"], "automated": f["automated"],
                                             "accepted": ok, "removed": false, "comment": "" }))
                            .collect();
                        json!({ "facts": facts }).to_string()
                    }
                    _ => String::new(),
                };
                self.goals
                    .decide(target, decision, feedback, &result, by)
                    .await?;
                Ok(format!(
                    "decided: the {kind} proposal, {}.",
                    args["decision"]
                ))
            }
        }
    }

    /// The orchestrator's queue tools: only the session orchestrating its repository, while the switch is on.
    async fn queue_tool(
        &self,
        name: &str,
        args: &serde_json::Value,
        session: &str,
    ) -> Result<String, AppError> {
        use crate::proto::anvil::v1::WorkState;
        let list = self.goals.watch_work().borrow().clone();
        let Some(o) = list.orchestrations.iter().find(|o| o.session_id == session) else {
            return Err(AppError::Precondition(
                "Only the orchestrating session uses the queue tools, while its repository's Orchestrate switch is \
                 on."
                    .into(),
            ));
        };
        let items: Vec<_> = list
            .repositories
            .iter()
            .filter(|r| same_folder(&r.cwd, &o.cwd))
            .flat_map(|r| r.items.iter())
            .collect();
        let mine = |id: &str| {
            items
                .iter()
                .find(|i| {
                    i.issue_id == id
                        && i.state.as_known().unwrap_or_default() == WorkState::WORK_STATE_QUEUED
                })
                .map(|i| i.issue_id.clone())
                .ok_or_else(|| {
                    AppError::Invalid(
                        "That issue isn't queued in this repository: queue_list shows what is."
                            .into(),
                    )
                })
        };
        match name {
            "queue_list" => {
                let mut out = format!(
                    "Work queue of {}: {} of your budget of {} left.\n",
                    o.cwd,
                    o.budget.saturating_sub(o.queued),
                    o.budget
                );
                if items.is_empty() {
                    out += "(empty)\n";
                }
                for i in &items {
                    let state = match i.state.as_known().unwrap_or_default() {
                        WorkState::WORK_STATE_RUNNING => "running",
                        _ => "queued",
                    };
                    let how = if i.one_shot { "one-shot" } else { "goal" };
                    out += &format!("- {state} · {how} · {} \"{}\"\n", i.issue_id, i.title);
                }
                Ok(out)
            }
            "queue_add" => {
                let id = self
                    .resolve_issue(args["issue"].as_str().unwrap_or_default())
                    .await?;
                let one_shot = args["one_shot"].as_bool().unwrap_or(false);
                self.goals.orchestrator_add(session, &id, one_shot).await
            }
            "queue_move" => {
                let id = mine(
                    &self
                        .resolve_issue(args["issue"].as_str().unwrap_or_default())
                        .await?,
                )?;
                let to = args["to"].as_u64().unwrap_or_default();
                self.goals
                    .move_work(&id, usize::try_from(to).unwrap_or(usize::MAX))
                    .await?;
                Ok("moved.".into())
            }
            "queue_remove" => {
                let id = mine(
                    &self
                        .resolve_issue(args["issue"].as_str().unwrap_or_default())
                        .await?,
                )?;
                self.goals.remove_work(&id).await?;
                Ok("removed from the queue.".into())
            }
            _ => Err(AppError::Invalid(format!("No tool named {name}"))),
        }
    }

    async fn goal_covers(
        &self,
        args: &serde_json::Value,
        session: &str,
    ) -> Result<String, AppError> {
        let named: Vec<&str> = args["issues"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        if named.is_empty() {
            return Err(AppError::Invalid("Name at least one issue.".into()));
        }
        let mut ids = vec![];
        for n in named {
            ids.push(self.resolve_issue(n).await?);
        }
        let recorded = self.goals.cover(session, ids).await?;
        Ok(format!(
            "recorded {recorded} more: they close with the goal's own issue when its pull request merges."
        ))
    }

    /// An issue's id from its id, a prefix of it, or its itsaplan key; several matches are refused, with each named.
    async fn resolve_issue(&self, named: &str) -> Result<String, AppError> {
        let q = named.trim();
        // A key names one issue, archived or not (the list leaves archived ones out).
        let keyed: Option<String> = sqlx::query_scalar(
            "SELECT issue_id FROM itsaplan_issues WHERE itsaplan_key = ? COLLATE NOCASE",
        )
        .bind(q)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(id) = keyed {
            return Ok(id);
        }
        let all = self.issues.list().await?;
        let found: Vec<&Issue> = all
            .iter()
            .filter(|i| {
                i.id.starts_with(q)
                    || (!i.itsaplan_key.is_empty() && i.itsaplan_key.eq_ignore_ascii_case(q))
            })
            .collect();
        match found.as_slice() {
            // An exact id, or none matched: the id as given (an archived issue is not in the list).
            [] => Ok(q.to_owned()),
            [one] => Ok(one.id.clone()),
            many if many.iter().any(|i| i.id == q) => Ok(q.to_owned()),
            many => Err(AppError::Invalid(format!(
                "{q:?} names {} issues; give more of the id:\n{}",
                many.len(),
                many.iter()
                    .map(|i| issue_line(i))
                    .collect::<Vec<_>>()
                    .join("\n")
            ))),
        }
    }
}

/// The issues `query` names: its id prefix, its itsaplan key, or every word of it in the title (any case).
fn find_issues<'a>(all: &'a [Issue], query: &str) -> Vec<&'a Issue> {
    let q = query.trim().to_lowercase();
    let words: Vec<&str> = q.split_whitespace().collect();
    all.iter()
        .filter(|i| {
            i.id.starts_with(&q)
                || (!i.itsaplan_key.is_empty() && i.itsaplan_key.eq_ignore_ascii_case(&q))
                || {
                    let title = i.title.to_lowercase();
                    words.iter().all(|w| title.contains(w))
                }
        })
        .collect()
}

/// One found issue: id, title, type, state, itsaplan key, lane and priority.
fn issue_line(i: &Issue) -> String {
    let or_none = |s: &str| {
        if s.is_empty() {
            "none".to_owned()
        } else {
            s.to_owned()
        }
    };
    format!(
        "- {} \"{}\": {}, {}; itsaplan {}, lane {}, priority {}",
        i.id,
        i.title,
        i.r#type,
        or_none(&i.state),
        or_none(&i.itsaplan_key),
        or_none(&i.itsaplan_lane),
        or_none(&i.itsaplan_priority)
    )
}

#[cfg(test)]
mod goal_status_tests {
    use super::goal_status;
    use crate::proto::anvil::v1::{GetGoalResponse, Goal, GoalGroup, GoalStep};

    fn step(id: &str, done: bool) -> GoalStep {
        GoalStep {
            id: id.into(),
            text: format!("do {id}"),
            done_ms: i64::from(done),
            ..Default::default()
        }
    }

    fn goal(groups: Vec<GoalGroup>) -> GetGoalResponse {
        GetGoalResponse {
            goal: Goal {
                id: "g1".into(),
                slug: "s".into(),
                title: "T".into(),
                progress: "ready".into(),
                issue_id: "i1".into(),
                issue_title: "Issue".into(),
                ..Default::default()
            }
            .into(),
            groups,
            ..Default::default()
        }
    }

    #[test]
    fn each_group_shows_its_state_and_the_goal_what_it_waits_on() {
        let closed = GoalGroup {
            n: 1,
            title: "One".into(),
            state: "closed".into(),
            pr_url: "https://f/pulls/9".into(),
            pr_open: true,
            steps: vec![step("1.1", true)],
            ..Default::default()
        };
        let running = GoalGroup {
            n: 2,
            title: "Two".into(),
            state: "running".into(),
            session_id: "t2".into(),
            branch: "s-2".into(),
            steps: vec![step("2.1", true), step("2.2", false)],
            ..Default::default()
        };
        let out = goal_status(&goal(vec![closed.clone(), running]), &[], None);
        assert!(
            out.starts_with("goal g1 (s): ready: T\nissue i1: Issue\n"),
            "{out}"
        );
        assert!(
            out.contains("group 1 \"One\": closed; PR https://f/pulls/9; steps 1/1 done\n"),
            "{out}"
        );
        assert!(
            out.contains("group 2 \"Two\": running; session t2; branch s-2; steps 1/2 done\n"),
            "{out}"
        );
        // The goal's PR waits on the reader only once no group is left to run: the running group decides.
        assert!(
            out.ends_with("waits on: group 2's session: step 2.2 do 2.2\n"),
            "{out}"
        );

        let done = GoalGroup {
            state: "done".into(),
            ..closed
        };
        let all_done = GoalGroup {
            n: 2,
            state: "running".into(),
            steps: vec![step("2.1", true)],
            ..Default::default()
        };
        let out = goal_status(&goal(vec![done.clone(), all_done]), &[], None);
        assert!(
            out.ends_with("waits on: the reader to close group 2\n"),
            "{out}"
        );
        let open = GoalGroup {
            n: 2,
            state: "running".into(),
            steps: vec![step("2.2", false)],
            ..Default::default()
        };
        let out = goal_status(&goal(vec![done.clone(), open]), &[], None);
        assert!(
            out.ends_with("waits on: group 2's session: step 2.2 do 2.2\n"),
            "{out}"
        );
        let on_pr = GoalGroup {
            state: "closed".into(),
            ..done.clone()
        };
        let out = goal_status(&goal(vec![on_pr.clone()]), &[], None);
        assert!(
            out.ends_with(
                "waits on: the reader's approval and merge of the goal's PR: https://f/pulls/9\n"
            ),
            "{out}"
        );
        let no_pr = GoalGroup {
            pr_url: String::new(),
            pr_open: false,
            ..on_pr.clone()
        };
        let out = goal_status(&goal(vec![no_pr]), &[], None);
        assert!(
            out.ends_with("waits on: the reader's Group done for group 1\n"),
            "{out}"
        );
        // Its PR closed unmerged: the link stays, but nothing will merge it.
        let pr_closed = GoalGroup {
            pr_open: false,
            ..on_pr
        };
        let out = goal_status(&goal(vec![pr_closed]), &[], None);
        assert!(
            out.ends_with("waits on: the reader's Group done for group 1\n"),
            "{out}"
        );
        // A proposal waiting for the reader comes first.
        let out = goal_status(&goal(vec![done.clone()]), &["draft".into()], None);
        assert!(
            out.ends_with("waits on: the reader's decision on the draft\n"),
            "{out}"
        );
        // Then a waiting inbox thread a session of the goal wrote last in; another session's thread isn't its.
        use crate::proto::anvil::v1::{InboxMessage, InboxThread};
        let asked = goal(vec![GoalGroup {
            session_id: "s1".into(),
            ..done
        }]);
        let thread = |session: &str| InboxThread {
            id: "t1".into(),
            subject: "Which port?".into(),
            waiting: true,
            messages: vec![InboxMessage {
                session_id: session.into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let threads = [thread("other"), thread("s1")];
        let t = super::waiting_thread(&asked, &threads);
        assert_eq!(t.map(|t| &t.messages[0].session_id), Some(&"s1".to_owned()));
        let out = goal_status(&asked, &[], t);
        assert!(
            out.ends_with("waits on: an answer in inbox thread t1 \"Which port?\"\n"),
            "{out}"
        );
        assert!(super::waiting_thread(&asked, &threads[..1]).is_none());
        // Once someone else answered, the goal session's thank-you doesn't hold the goal.
        let msg = |session: &str| InboxMessage {
            session_id: session.into(),
            ..Default::default()
        };
        let talk = |ms: Vec<InboxMessage>| InboxThread {
            id: "t2".into(),
            waiting: true,
            messages: ms,
            ..Default::default()
        };
        for answerer in ["", "poc"] {
            let thanked = [talk(vec![msg("s1"), msg(answerer), msg("s1")])];
            assert!(
                super::waiting_thread(&asked, &thanked).is_none(),
                "{answerer:?}"
            );
        }
        // An unanswered choice question still holds it, answered or not.
        use crate::proto::anvil::v1::InboxQuestion;
        let mut ask = msg("s1");
        ask.questions = vec![InboxQuestion {
            id: "q".into(),
            ..Default::default()
        }];
        let open = [talk(vec![msg("s1"), msg(""), ask])];
        assert!(super::waiting_thread(&asked, &open).is_some());
        // So does a held message.
        let mut held = msg("s1");
        held.held = true;
        let open = [talk(vec![msg("s1"), msg(""), held])];
        assert!(super::waiting_thread(&asked, &open).is_some());
    }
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

impl Mcp {
    /// The inbox tools: `inbox_read` and `inbox_send`, for `session`, which runs in `cwd`.
    async fn inbox_tool(
        &self,
        name: &str,
        args: &serde_json::Value,
        session: &str,
        cwd: &str,
    ) -> Result<String, AppError> {
        use crate::local::inbox::{Message, Question};
        let field = |k: &str| args[k].as_str().unwrap_or_default().trim().to_owned();
        let thread = field("thread");
        let proposal = field("proposal");
        if name == "inbox_read" && !proposal.is_empty() {
            let cwd = self.contact_cwd(session).await?;
            let p = self.contact_proposal(session, &cwd, &proposal).await?;
            if p.kind == "itsaplan" {
                return Err(AppError::Invalid(
                    "Writes to itsaplan stay the reader's: the Inbox page shows them.".into(),
                ));
            }
            return Ok(proposal_text(&p));
        }
        if name == "inbox_send" {
            let tags: Vec<String> = match &args["tags"] {
                serde_json::Value::Null => vec![],
                v => serde_json::from_value(v.clone())
                    .map_err(|e| AppError::Invalid(format!("tags: {e}")))?,
            };
            let questions: Vec<Question> = match &args["questions"] {
                serde_json::Value::Null => vec![],
                v => serde_json::from_value(v.clone())
                    .map_err(|e| AppError::Invalid(format!("questions: {e}")))?,
            };
            let message = Message {
                actor: Actor::Session(session.to_owned()),
                body: field("body"),
                tags,
                questions,
            };
            let sent = match thread.is_empty() {
                true => {
                    let folder = match field("repository") {
                        r if r.is_empty() => cwd.to_owned(),
                        r => r,
                    };
                    self.inbox
                        .start_thread(&folder, &field("subject"), message)
                        .await?
                }
                false => self.inbox.send(&thread, message).await?,
            };
            let held = match sent.held {
                true => {
                    " It waits for the reader's OK: 3 agent messages came since the reader last wrote here."
                }
                false => "",
            };
            let contact = match sent.contact_missing {
                true => {
                    " The point of contact's repository session isn't running, so the reader answers this one."
                }
                false => "",
            };
            return Ok(format!(
                "Sent: message {} in thread {}.{held}{contact}",
                sent.message_id, sent.thread_id
            ));
        }
        let inbox = self.inbox.watch().borrow().clone();
        if !thread.is_empty() {
            let Some(t) = inbox.threads.iter().find(|t| t.id == thread) else {
                return Err(AppError::Invalid(format!("No thread {thread}.")));
            };
            let mut out = format!("Thread {}: {} ({})\n", t.id, t.subject, t.repo);
            for m in &t.messages {
                let who = match m.author.as_str() {
                    "reader" => "the reader".to_owned(),
                    _ if m.session_id == session => "you".to_owned(),
                    _ if m.goal_title.is_empty() => format!("{} ({})", m.sender, m.session_id),
                    _ => format!(
                        "{} · {} (goal {}) ({})",
                        m.sender, m.goal_title, m.goal_id, m.session_id
                    ),
                };
                out.push_str(&format!("\n[{}] {who}, {}", m.id, m.at));
                if m.held {
                    out.push_str(" — held: waits for the reader's OK");
                }
                out.push_str(&format!("\n{}\n", m.body));
                if !m.tags.is_empty() {
                    let names: Vec<_> = m
                        .tags
                        .iter()
                        .map(|t| match t.session_id == session {
                            true => "you".to_owned(),
                            false => t.session_name.clone(),
                        })
                        .collect();
                    out.push_str(&format!("Tagged: {}\n", names.join(", ")));
                }
                for q in &m.questions {
                    let options: Vec<_> = q.options.iter().map(|o| o.label.as_str()).collect();
                    let state = match q.answer.is_empty() {
                        true => "open".to_owned(),
                        false => format!("answered: {}", q.answer.join(", ")),
                    };
                    out.push_str(&format!(
                        "Question {}: {} [{}] ({state})\n",
                        q.id,
                        q.prompt,
                        options.join(" | ")
                    ));
                }
            }
            return Ok(out);
        }
        let folder = match field("repository") {
            r if r.is_empty() => cwd.to_owned(),
            r => r,
        };
        let repo = crate::local::main_checkout(&folder).await?;
        let line = |t: &crate::proto::anvil::v1::InboxThread| {
            let last = t
                .messages
                .last()
                .map_or(String::new(), |m| match m.author.as_str() {
                    "reader" => "the reader".to_owned(),
                    _ => m.sender.clone(),
                });
            format!(
                "- {} · {} · {} messages · last: {last}\n",
                t.id,
                t.subject,
                t.messages.len()
            )
        };
        let sessions = self.terminals.watch().borrow().sessions.clone();
        let proposals = self.issues.watch().borrow().proposals.clone();
        let items = inbox_items(&inbox, &proposals, &sessions);
        let mut out =
            format!("Inbox of {repo}: everything the Inbox page shows for it, oldest first.\n");
        let here: Vec<_> = items
            .iter()
            .filter(|i| same_folder(&i.repo, &repo))
            .collect();
        if here.is_empty() {
            out.push_str("(nothing)\n");
        }
        for i in &here {
            out.push_str(&format!(
                "- {} · {} · {} · arrived {} · waits on: {}\n",
                i.kind, i.subject, i.what, i.at, i.waits
            ));
        }
        let tagged: Vec<_> = inbox
            .threads
            .iter()
            .filter(|t| {
                !same_folder(&t.repo, &repo)
                    && t.messages
                        .iter()
                        .any(|m| m.tags.iter().any(|g| g.session_id == session))
            })
            .collect();
        if !tagged.is_empty() {
            out.push_str("\nThreads elsewhere that tag you:\n");
            tagged.iter().for_each(|t| out.push_str(&line(t)));
        }
        out.push_str("\nRunning sessions you can tag:\n");
        for s in sessions
            .iter()
            .filter(|s| s.running && s.kind != "shell" && s.id != session)
        {
            let name = match s.title.is_empty() {
                true => format!("{} · {}", s.kind, s.cwd),
                false => s.title.clone(),
            };
            out.push_str(&format!("- {}: {name}\n", s.id));
        }
        let elsewhere = items
            .iter()
            .filter(|i| !same_folder(&i.repo, &repo) && i.waiting)
            .count();
        out.push_str(&format!(
            "\n{elsewhere} waiting for the reader in other repositories (inbox_read with `repository` lists them).\n"
        ));
        Ok(out)
    }
}

/// A waiting proposal in full, for the point of contact that decides it: its kind, title and markdown, then an
/// interview's questions or the facts, each with the id `decide` takes.
fn proposal_text(p: &crate::proto::anvil::v1::Proposal) -> String {
    let mut out = format!(
        "{} proposal from session {}, put up {}: {}\n\n{}\n",
        p.kind,
        p.session_id,
        p.at,
        p.title,
        p.body.trim()
    );
    let json: serde_json::Value = serde_json::from_str(&p.json).unwrap_or_default();
    match p.kind.as_str() {
        "interview" => {
            out += "\n## Questions (answer each with decide's `answers`: {question: its id, answer})\n\n";
            for q in json["questions"].as_array().into_iter().flatten() {
                out += &format!(
                    "- {}: {}\n",
                    q["id"].as_str().unwrap_or_default(),
                    q["prompt"].as_str().unwrap_or_default()
                );
                for o in q["options"].as_array().into_iter().flatten() {
                    out += &format!("  - {}\n", o["label"].as_str().unwrap_or_default());
                }
            }
        }
        "facts" => {
            out += "\n## Facts\n\n";
            for f in json["facts"].as_array().into_iter().flatten() {
                out += &format!(
                    "- {}{}: {}\n",
                    f["id"].as_str().unwrap_or_default(),
                    if f["automated"] == true {
                        " (automated)"
                    } else {
                        ""
                    },
                    f["text"].as_str().unwrap_or_default()
                );
            }
        }
        _ => {}
    }
    out
}

/// One row of the inbox as `inbox_read` lists it: what the Inbox page shows, never a body, a key or a token.
pub(crate) struct InboxItem {
    pub repo: String,
    pub kind: &'static str,
    /// Its issue, PR or goal.
    pub subject: String,
    pub what: String,
    pub at: String,
    pub waits: String,
    /// It counts in the reader's badge.
    pub waiting: bool,
    /// Its title for the reader, without ids.
    pub title: String,
    /// The Inbox page's query that opens it.
    pub open: String,
}

/// Every row of the inbox, by repository: open threads, proposals waiting for the reader, manual steps asked of
/// them and red CI cards, oldest first. A proposal's repository is its session's.
pub(crate) fn inbox_items(
    inbox: &crate::proto::anvil::v1::WatchInboxResponse,
    proposals: &[crate::proto::anvil::v1::Proposal],
    sessions: &[crate::proto::anvil::v1::TerminalSession],
) -> Vec<InboxItem> {
    let mut items = vec![];
    for t in inbox.threads.iter().filter(|t| !t.closed) {
        let goal = t.messages.iter().find(|m| !m.goal_id.is_empty());
        let last = t.messages.last();
        let by = last.map_or(String::new(), |m| match m.author.as_str() {
            "reader" => "the reader".to_owned(),
            _ => m.sender.clone(),
        });
        items.push(InboxItem {
            repo: t.repo.clone(),
            kind: "thread",
            subject: goal.map_or("no goal".to_owned(), |m| {
                format!("goal {} ({})", m.goal_title, m.goal_id)
            }),
            what: format!(
                "{} · {} · {} messages · last: {by}",
                t.id,
                t.subject,
                t.messages.len()
            ),
            at: last.map_or(t.updated_at.clone(), |m| m.at.clone()),
            waits: match t.waiting {
                true => "the reader's reply".to_owned(),
                false => "no one: the reader wrote last".to_owned(),
            },
            waiting: t.waiting,
            title: t.subject.clone(),
            open: format!("thread={}", t.id),
        });
    }
    for p in proposals {
        let Some(s) = sessions.iter().find(|s| s.id == p.session_id) else {
            continue;
        };
        let (kind, subject) = match p.kind.as_str() {
            "issue" => ("issue proposal", format!("issue {}", p.issue_id)),
            "interview" => ("interview", format!("goal {}", p.goal_id)),
            "facts" => ("facts proposal", format!("goal {}", p.goal_id)),
            "plan" | "draft" => ("plan proposal", format!("goal {}", p.goal_id)),
            "verify" => ("verify correction", format!("goal {}", p.goal_id)),
            "itsaplan" => ("itsaplan write", "itsaplan".to_owned()),
            _ => ("proposal", format!("issue {}", p.issue_id)),
        };
        let from = match s.title.is_empty() {
            true => s.id.clone(),
            false => s.title.clone(),
        };
        items.push(InboxItem {
            repo: s.repo.clone(),
            kind,
            subject,
            what: format!("{} (from {from}, session {})", p.title, p.session_id),
            at: p.at.clone(),
            waits: "the reader's decision on the Inbox page".to_owned(),
            waiting: true,
            title: p.title.clone(),
            open: format!("proposal={}", p.session_id),
        });
    }
    for st in &inbox.steps {
        items.push(InboxItem {
            repo: st.repo.clone(),
            kind: "manual step",
            subject: format!("goal {} ({})", st.goal_title, st.goal_id),
            what: format!("step {} of group {}: {}", st.step_id, st.group_n, st.text),
            at: st.at.clone(),
            waits: "the reader to check it and tick it".to_owned(),
            waiting: true,
            title: st.text.clone(),
            open: format!("step={} {}", st.goal_id, st.step_id),
        });
    }
    for c in &inbox.ci {
        let subject = match c.target.starts_with('#') {
            true => format!("PR {} ({})", c.target, c.url),
            false => format!("branch {} ({})", c.target, c.url),
        };
        let checks: Vec<&str> = c.failures.iter().map(|f| f.check.as_str()).collect();
        items.push(InboxItem {
            repo: c.repo.clone(),
            kind: "red CI",
            subject,
            what: format!("{} failing: {}", c.failures.len(), checks.join(", ")),
            at: c.at.clone(),
            waits: match c.rerun {
                true => "a Rerun: every failure is a known flake".to_owned(),
                false => "a fix".to_owned(),
            },
            waiting: true,
            title: format!("CI on {}", c.target),
            open: format!("ci={}", c.id),
        });
    }
    items.sort_by(|a, b| a.at.cmp(&b.at));
    items
}

//! The workbench's way in: its chat reads this repository's issues, goals and code with five of the agents' tools. Its
//! token is its own (`workbench::editor`) and opens nothing else here: no session, no hook, no tool that changes
//! anything.

use super::*;
use crate::workbench::editor::{Editor, Opens};

/// All it may call.
const TOOLS: [&str; 5] = [
    "issue_find",
    "issue_list",
    "issue_history",
    "goal_status",
    "code_search",
];
const WRONG_TOKEN: &str =
    "Anvil refused the call: wrong or missing editor token. Load the workbench's page again.";
const INSTRUCTIONS: &str = "Anvil's issues, goals and code index, read-only. \"This repository\" is the folder open in the editor.";

/// `Hello::input` of the `editor` kind.
#[derive(Deserialize)]
struct Opened {
    folder: String,
}

struct EditorMcp {
    mcp: Mcp,
    editor: Handle<Editor>,
    token: Secret,
    /// The folder the page has open.
    folder: String,
}

pub(super) async fn connection(
    mcp: Mcp,
    editor: Handle<Editor>,
    hello: Hello,
    read: impl AsyncRead + Unpin + Send + 'static,
    mut write: impl AsyncWrite + Unpin + Send + 'static,
) {
    let refusal = |why: &str| json!({ "error": why });
    let opened = serde_json::from_value::<Opened>(hello.input);
    let mut me = EditorMcp {
        mcp,
        editor,
        token: Secret(hello.token),
        folder: String::new(),
    };
    let answer = match opened {
        _ if !me.token_opens().await => refusal(WRONG_TOKEN),
        Ok(Opened { folder }) if Path::new(&folder).is_absolute() => {
            me.folder = folder;
            json!({})
        }
        _ => refusal("Anvil refused the call: no folder is open"),
    };
    let wrote = write.write_all(format!("{answer}\n").as_bytes()).await;
    if wrote.is_err() || me.folder.is_empty() {
        return;
    }
    // Serves until the relay closes.
    match me.serve((read, write)).await {
        Ok(running) => {
            if let Err(e) = running.waiting().await {
                eprintln!("anvil: the editor's MCP session failed: {e}");
            }
        }
        Err(e) => eprintln!("anvil: the editor's MCP session did not start: {e}"),
    }
}

impl EditorMcp {
    async fn token_opens(&self) -> bool {
        let opens = self.editor.send(Opens(self.token.clone())).await;
        opens.unwrap_or(false)
    }

    async fn read(&self, request: CallToolRequestParams) -> Result<String, AppError> {
        let refuse = |why: &str| Err(AppError::Precondition(why.to_owned()));
        // As the workbench's chat itself: there in Pair mode, gone in Quiet.
        if let Some(why) = self.mcp.terminals.current_mode().pair_start_refusal() {
            return refuse(why);
        }
        // Asked again at each call: a connection can outlast its token.
        if !self.token_opens().await {
            return refuse(WRONG_TOKEN);
        }
        let name = request.name.as_ref();
        if !TOOLS.contains(&name) {
            return refuse(&format!(
                "The editor may not call {name}: it has {}.",
                TOOLS.join(", ")
            ));
        }
        let args = serde_json::Value::Object(request.arguments.unwrap_or_default());
        self.mcp.read_tool(name, &args, &self.folder).await
    }
}

impl ServerHandler for EditorMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            // VS Code names the tools after it: `mcp_anvil_issue_find`.
            .with_server_info(rmcp::model::Implementation::new(
                "anvil",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let mine = ledger_tools()
            .into_iter()
            .filter(|t| TOOLS.contains(&t.name.as_ref()))
            // They change nothing, so VS Code needn't ask before each call.
            .map(|t| t.annotate(rmcp::model::ToolAnnotations::new().read_only(true)));
        Ok(ListToolsResult::with_all_items(mine.collect()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        match self.read(request).await {
            Ok(t) => text(t),
            Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
                Ok(CallToolResult::error(vec![ContentBlock::text(m)]).into())
            }
            Err(e) => Err(McpError::internal_error(format!("{e:?}"), None)),
        }
    }
}

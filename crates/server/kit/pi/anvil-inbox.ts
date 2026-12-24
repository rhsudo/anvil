// Anvil's inbox for pi (goals/sessions-message-each-other-through-anvi): what the inbox gave this session reaches the
// agent after each tool and before pi settles, as Claude Code's hooks do (`anvil hook inbox`). The system prompt sends
// the agent to the inbox for anything that needs the reader. It also tells Anvil which conversation pi is in, so its
// Resume opens that one. Installed by Anvil, which fills in its socket; edits are
// overwritten.
import { connect } from "node:net";
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";

const SOCKET = "__ANVIL_SOCKET__";

export const PROMPT =
	"Anvil's inbox: bring anything that needs the reader (a question, a decision, a blocker, a finding to look at) to " +
	"Anvil's inbox with inbox_send. inbox_read shows the whole inbox: the threads, the proposals waiting for the " +
	"reader, the manual steps asked of them and red CI, for this repository, and a count of what waits elsewhere; " +
	"with a thread, its messages. Messages for you arrive on their own. If a " +
	"Plannotator inbox tool is available in this session, ask the reader to turn it off: Anvil's inbox replaces it.";

/// One line to Anvil's socket (crates/server/src/local/mcp.rs, `Hello`), one line back.
export function ask(socket: string, hello: object): Promise<{ text?: string }> {
	return new Promise((resolve, reject) => {
		const s = connect(socket, () => s.write(JSON.stringify(hello) + "\n"));
		let text = "";
		s.setEncoding("utf8");
		s.on("data", (chunk: string) => {
			text += chunk;
			const end = text.indexOf("\n");
			if (end < 0) return;
			s.end();
			try {
				resolve(JSON.parse(text.slice(0, end)) as { text?: string });
			} catch (e) {
				reject(e instanceof Error ? e : new Error(String(e)));
			}
		});
		s.on("error", reject);
		s.on("close", () => reject(new Error("Anvil closed the connection")));
	});
}

/// What the inbox gave this session, or "" (nothing, not an Anvil session, or Anvil unreachable).
export async function take(socket: string): Promise<string> {
	const token = process.env.ANVIL_MCP_TOKEN;
	const session = process.env.ANVIL_SESSION;
	if (!token || !session) return "";
	try {
		return String((await ask(socket, { kind: "inbox", token, session, input: null })).text ?? "");
	} catch {
		return "";
	}
}

/// Tells Anvil the conversation the reader's pi is in and its file: `/new`, `/resume` and `/fork` change them. Not a
/// subagent's (no terminal UI), nor one pi doesn't save.
async function report(ctx: ExtensionContext): Promise<void> {
	const token = process.env.ANVIL_MCP_TOKEN;
	const session = process.env.ANVIL_SESSION;
	const file = ctx.sessionManager.getSessionFile();
	if (!token || !session || !file || ctx.mode !== "tui") return;
	const input = { id: ctx.sessionManager.getSessionId(), file };
	// Anvil away: the next turn tells it.
	await ask(SOCKET, { kind: "conversation", token, session, input }).catch(() => {});
}

export default function (pi: ExtensionAPI) {
	// Never awaited: pi doesn't wait for Anvil.
	pi.on("session_start", (_event, ctx) => void report(ctx));
	pi.on("agent_start", (_event, ctx) => void report(ctx));

	pi.on("before_agent_start", async (event) => ({ systemPrompt: `${event.systemPrompt}\n\n${PROMPT}` }));

	pi.on("tool_result", async (event) => {
		const text = await take(SOCKET);
		if (!text) return;
		return {
			content: [...event.content, { type: "text" as const, text }],
			structuredContent: event.structuredContent,
		};
	});

	pi.on("agent_before_settle", async (event) => {
		const text = await take(SOCKET);
		if (!text) return;
		return {
			entries: [...event.entries, { type: "custom_message", customType: "anvil-inbox", content: text, display: true }],
			continue: true,
		};
	});
}

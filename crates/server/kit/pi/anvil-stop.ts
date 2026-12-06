// Anvil's Stop hook for pi (goals/group-sessions): before pi settles, Anvil is asked whether this session may stop.
// A running group session with open steps is sent back to work once, as Claude Code's Stop hook does; the next stop
// passes. Any other session always passes. Installed by Anvil, which fills in its socket; edits are overwritten.
import { connect } from "node:net";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

const SOCKET = "__ANVIL_SOCKET__";

type Answer = { decision?: string; reason?: string };

/// One line to Anvil's socket (crates/server/src/local/mcp.rs, `Hello`), one line back.
export function ask(socket: string, hello: object): Promise<Answer> {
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
				resolve(JSON.parse(text.slice(0, end)) as Answer);
			} catch (e) {
				reject(e instanceof Error ? e : new Error(String(e)));
			}
		});
		s.on("error", reject);
		s.on("close", () => reject(new Error("Anvil closed the connection")));
	});
}

export default function (pi: ExtensionAPI) {
	// The last settle was blocked: this one passes (Claude Code's `stop_hook_active`).
	let blocked = false;

	pi.on("agent_before_settle", async (event) => {
		const token = process.env.ANVIL_MCP_TOKEN;
		const session = process.env.ANVIL_SESSION;
		if (!token || !session) return;
		const again = blocked;
		blocked = false;
		let answer: Answer;
		try {
			answer = await ask(SOCKET, { kind: "stop", token, session, input: { stop_hook_active: again } });
		} catch {
			// Anvil unreachable: let pi stop.
			return;
		}
		if (answer.decision !== "block") return;
		blocked = true;
		return {
			entries: [
				...event.entries,
				{ type: "custom_message", customType: "anvil-stop", content: String(answer.reason ?? ""), display: true },
			],
			continue: true,
		};
	});
}

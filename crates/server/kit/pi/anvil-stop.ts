// Anvil's Stop hook for pi (goals/group-sessions): before pi settles, Anvil is asked whether this session may stop.
// A running group session with open steps is sent back to work once, as Claude Code's Stop hook does; the next stop
// passes. Any other session always passes. Installed by Anvil, which fills in its address; edits are overwritten.
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

const HOOK = "__ANVIL_HOOK_URL__";

export default function (pi: ExtensionAPI) {
	// The last settle was blocked: this one passes (Claude Code's `stop_hook_active`).
	let blocked = false;

	pi.on("agent_before_settle", async (event) => {
		const token = process.env.ANVIL_MCP_TOKEN;
		const session = process.env.ANVIL_SESSION;
		if (!token || !session) return;
		const again = blocked;
		blocked = false;
		let answer: { decision?: string; reason?: string };
		try {
			const r = await fetch(HOOK, {
				method: "POST",
				headers: { authorization: `Bearer ${token}`, "x-anvil-session": session, "content-type": "application/json" },
				body: JSON.stringify({ stop_hook_active: again }),
			});
			answer = await r.json();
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

// Anvil's plan mode for pi (goals/group-sessions): `--plan` starts pi read-only. No edit or write, and bash only for
// reading, until the agent calls exit_plan_mode with its plan and the reader approves it. In a group session the plan
// waits for the reader in Anvil, as the group's draft (goals/workflow-in-app, the draft gate); Anvil unreachable keeps
// plan mode. Elsewhere the reader approves it in this terminal. A restart resumes without `--plan`, so an approved
// plan is not asked again. Installed by Anvil, which fills in its socket; edits are overwritten.
//
// The bash filter is best-effort (an allowlist cannot know every command's side effects, nor a repository's git
// config): the reader's approval is the real gate.
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { ask } from "./anvil-stop.ts";

const SOCKET = "__ANVIL_SOCKET__";

const WRITES = new Set(["edit", "write"]);
// One command, never chained, redirected, substituted or spread over lines.
const CHAINS = /[;&|<>`$\n\r]/;
const PLAIN = new Set(["ls", "cat", "head", "tail", "grep", "wc", "pwd", "tree"]);
// Flags that make an otherwise reading command run or write something.
const FIND_WRITES = new Set(["-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls"]);
const GIT_READS = new Set(["status", "log", "diff", "show", "blame"]);
const BRANCH_READS = new Set(["--show-current", "--list", "-a", "-r", "-v", "-vv", "--all", "--remotes"]);

/** A bash command plan mode lets through: one that only reads. */
export function readOnly(command: string): boolean {
	const c = command.trim();
	if (!c || CHAINS.test(c)) return false;
	const [cmd, ...args] = c.split(/\s+/);
	if (PLAIN.has(cmd)) return true;
	if (cmd === "rg") return !args.some((a) => a.startsWith("--pre"));
	if (cmd === "find") return !args.some((a) => FIND_WRITES.has(a));
	if (cmd === "fd") return !args.some((a) => a === "-x" || a === "-X" || a.startsWith("--exec"));
	if (cmd !== "git") return false;
	const [sub, ...rest] = args;
	if (GIT_READS.has(sub)) return !rest.some((a) => a.startsWith("--output") || a === "--ext-diff");
	if (sub === "branch") return rest.every((a) => BRANCH_READS.has(a));
	return false;
}

/** The reader's decision on `plan` in Anvil, as the tool's answer; `null` when Anvil has no gate for this session. */
export async function fromAnvil(socket: string, env: Record<string, string | undefined>, plan: string): Promise<{ approved: boolean; text: string } | null> {
	const token = env.ANVIL_MCP_TOKEN;
	const session = env.ANVIL_SESSION;
	if (!token || !session) return null;
	let answer: { decision?: string; feedback?: string; error?: string };
	try {
		answer = await ask(socket, { kind: "plan", token, session, input: { tool_input: { plan } } });
	} catch {
		answer = { error: "unreachable" };
	}
	if (answer.error !== undefined) {
		return { approved: false, text: "not approved: Anvil could not be reached, so plan mode holds. Try exit_plan_mode again when Anvil runs." };
	}
	if (answer.decision === undefined) return null;
	const feedback = answer.feedback?.trim() ? `\n\n# Feedback\n\n${answer.feedback.trim()}` : "";
	return answer.decision === "approved"
		? { approved: true, text: `approved: the reader approved the plan in Anvil. Plan mode is off; start the work.${feedback}` }
		: { approved: false, text: `not approved: revise the plan with the reader's feedback and call exit_plan_mode again.${feedback}` };
}

export default function (pi: ExtensionAPI) {
	let planning = false;

	pi.registerFlag("plan", {
		description: "Start in plan mode: read-only until the reader approves the plan",
		type: "boolean",
		default: false,
	});

	pi.on("session_start", async () => {
		if (pi.getFlag("plan") === true) planning = true;
	});

	pi.on("tool_call", async (event) => {
		if (!planning) return;
		if (WRITES.has(event.toolName)) {
			return {
				block: true,
				reason: "Plan mode: no edits until the reader approves your plan. Call exit_plan_mode with it.",
			};
		}
		if (event.toolName === "bash" && !readOnly(String((event.input as { command?: unknown }).command ?? ""))) {
			return {
				block: true,
				reason:
					"Plan mode: bash only reads (ls, cat, grep, git log…), one command at a time, until the reader approves your plan.",
			};
		}
	});

	pi.registerTool({
		name: "exit_plan_mode",
		label: "Exit plan mode",
		description: "Show the reader your plan and ask to start. Plan mode ends only when they approve it.",
		// Plain JSON Schema (pi validates any), so the file needs no import beyond pi's types.
		parameters: {
			type: "object",
			properties: { plan: { type: "string", description: "The plan, as markdown." } },
			required: ["plan"],
		},
		async execute(_id: string, params: { plan?: unknown }, _signal: unknown, _onUpdate: unknown, ctx: { ui: { confirm(title: string, body: string): Promise<boolean> } }) {
			if (!planning) {
				return { content: [{ type: "text", text: "Plan mode is off already: go on." }], details: {} };
			}
			const gate = await fromAnvil(SOCKET, process.env, String(params.plan));
			if (gate) {
				if (gate.approved) planning = false;
				return { content: [{ type: "text", text: gate.text }], details: { approved: gate.approved } };
			}
			const approved = await ctx.ui.confirm("Start with this plan?", String(params.plan));
			if (approved) planning = false;
			const text = approved
				? "approved: plan mode is off. Start the work."
				: "not approved: ask the reader what to change, revise the plan, and call exit_plan_mode again.";
			return { content: [{ type: "text", text }], details: { approved } };
		},
	});
}

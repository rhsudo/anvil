// Pair programmer's tools for pi: exactly web_search and web_fetch, both answered by Anvil's PairActor over its Unix
// socket with Pair's own per-chat token (never the MCP token). No built-in, file, shell or edit tools and no MCP
// servers. Installed by Anvil, which fills in its socket and token; edits are overwritten.
import { connect } from "node:net";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

const SOCKET = "__ANVIL_SOCKET__";

type Answer = { text?: string; error?: string };

/** The one-line hello sent to Anvil's socket (`crates/server/src/local/mcp.rs`, kind `pair`). */
export function hello(tool: string, args: Record<string, unknown>, env: Record<string, string | undefined> = process.env) {
	return {
		kind: "pair" as const,
		token: env.ANVIL_PAIR_TOKEN ?? "",
		session: env.ANVIL_SESSION ?? "",
		input: { tool, args },
	};
}

/** One line to Anvil's socket, one line back. */
export function ask(socket: string, payload: object): Promise<Answer> {
	return new Promise((resolve, reject) => {
		const s = connect(socket, () => s.write(JSON.stringify(payload) + "\n"));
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

/** Calls one Pair tool over `socket`, returning Anvil's text or a plain error line (never the token). */
export async function call(socket: string, tool: string, args: Record<string, unknown>, env: Record<string, string | undefined> = process.env): Promise<string> {
	try {
		const answer = await ask(socket, hello(tool, args, env));
		if (typeof answer.error === "string" && answer.error) return answer.error;
		return String(answer.text ?? "");
	} catch (e) {
		return `Anvil could not be reached: ${e instanceof Error ? e.message : String(e)}`;
	}
}

const result = (text: string) => ({ content: [{ type: "text" as const, text }], details: {} });

/** Registers Pair's only two tools; `socket` is the installed socket, or a temporary one in a test. */
export function register(pi: ExtensionAPI, socket: string = SOCKET) {
	pi.registerTool({
		name: "web_search",
		label: "Web search",
		description: "Search the web with Anvil's built-in search. Returns titles, URLs and snippets.",
		parameters: {
			type: "object",
			properties: { query: { type: "string", description: "The search query." } },
			required: ["query"],
		},
		async execute(_id: string, params: { query?: unknown }) {
			const text = await call(socket, "web_search", { query: String(params.query ?? "") });
			return result(text);
		},
	});
	pi.registerTool({
		name: "web_fetch",
		label: "Web fetch",
		description: "Fetch a page through Anvil's guarded fetch and return its Markdown.",
		parameters: {
			type: "object",
			properties: { url: { type: "string", description: "The http(s) URL to fetch." } },
			required: ["url"],
		},
		async execute(_id: string, params: { url?: unknown }) {
			const text = await call(socket, "web_fetch", { url: String(params.url ?? "") });
			return result(text);
		},
	});
}

export default function (pi: ExtensionAPI) {
	register(pi, SOCKET);
}

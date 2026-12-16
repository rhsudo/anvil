// The reader's research MCP servers for a pi plan session (.ai/plan-stage.md): Anvil passes their entries from the
// reader's own mcp.json in ANVIL_RESEARCH_MCP, and only to a plan session, which reads the web with its edits denied.
// Without it this does nothing. Installed by Anvil; edits are overwritten.
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

type Config = Parameters<ExtensionAPI["registerMcpServer"]>[1];

/** The servers to register, by name: `ANVIL_RESEARCH_MCP` read as an object, nothing when it is missing or unreadable. */
export function servers(raw: string | undefined): [string, Config][] {
	if (!raw) return [];
	try {
		const parsed: unknown = JSON.parse(raw);
		if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return [];
		return Object.entries(parsed as Record<string, Config>);
	} catch {
		return [];
	}
}

export default function (pi: ExtensionAPI) {
	for (const [name, config] of servers(process.env.ANVIL_RESEARCH_MCP)) {
		pi.registerMcpServer(name, config);
	}
}

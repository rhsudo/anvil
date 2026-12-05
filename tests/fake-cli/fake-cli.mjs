#!/usr/bin/env node
// A stand-in agent CLI for the terminal tests (never the real one): prints its arguments, then reads lines in raw
// mode like a TUI. `bell` rings the bell, `alt` switches to the alternate screen, anything else is answered. It
// reports each resize. `propose <title>` calls Anvil's `propose_issue` the way a New issue session's CLI does (its MCP
// entry in Anvil's CLI directory, the token and session from its environment) and prints the answer.
import { appendFileSync, mkdirSync, readFileSync } from 'node:fs';

// As Claude Code does in its config directory: the conversation in `projects/<cwd>/<session>.jsonl`.
const args = process.argv.slice(2);
function transcript(role, text) {
	const at = args.indexOf('--session-id');
	if (!process.env.CLAUDE_CONFIG_DIR || at < 0) return;
	const dir = `${process.env.CLAUDE_CONFIG_DIR}/projects/fake`;
	mkdirSync(dir, { recursive: true });
	appendFileSync(`${dir}/${args[at + 1]}.jsonl`, JSON.stringify({ type: role, message: { role, content: [{ type: 'text', text }] } }) + '\n');
}
if (args.includes('--')) transcript('user', args[args.length - 1]);

async function propose(title) {
	const dir = process.env.CLAUDE_CONFIG_DIR ?? process.env.PI_CODING_AGENT_DIR;
	if (!dir || !process.env.ANVIL_MCP_TOKEN) return 'no anvil mcp';
	const file = process.env.CLAUDE_CONFIG_DIR ? `${dir}/.claude.json` : `${dir}/mcp.json`;
	const { url } = JSON.parse(readFileSync(file, 'utf8')).mcpServers.anvil;
	const res = await fetch(url, {
		method: 'POST',
		headers: {
			'Content-Type': 'application/json',
			Accept: 'application/json, text/event-stream',
			'MCP-Protocol-Version': '2026-07-28',
			'Mcp-Method': 'tools/call',
			'Mcp-Name': 'propose_issue',
			Authorization: `Bearer ${process.env.ANVIL_MCP_TOKEN}`,
			'X-Anvil-Session': process.env.ANVIL_SESSION ?? ''
		},
		body: JSON.stringify({
			jsonrpc: '2.0',
			id: 1,
			method: 'tools/call',
			params: {
				name: 'propose_issue',
				arguments: { title, body: 'Reviews of big PRs are slow on the Changes tab.\n\nDone when a 2,000 line diff scrolls smoothly.' },
				_meta: { 'io.modelcontextprotocol/protocolVersion': '2026-07-28', 'io.modelcontextprotocol/clientCapabilities': {} }
			}
		})
	});
	const r = await res.json();
	return r.result?.content?.[0]?.text ?? r.error?.message ?? `HTTP ${res.status}`;
}
process.stdout.write(`argv:${process.argv.slice(2).join('|')}\r\nready\r\n`);
process.stdin.setRawMode(true);
process.stdout.on('resize', () => process.stdout.write(`size:${process.stdout.columns}x${process.stdout.rows}\r\n`));
let line = '';
process.stdin.on('data', (chunk) => {
	for (const ch of chunk.toString()) {
		if (ch === '\x03') process.exit(0);
		if (ch !== '\r') {
			line += ch;
			process.stdout.write(ch);
			continue;
		}
		process.stdout.write('\r\n');
		if (line === 'bell') process.stdout.write('\x07rang\r\n');
		else if (line === 'exit') process.exit(0);
		else if (line === 'alt') process.stdout.write('\x1b[?1049h\x1b[HALT SCREEN\r\n');
		else if (line.startsWith('propose ')) {
			transcript('assistant', `I propose: ${line.slice(8)}`);
			process.stdout.write('proposed, waiting\r\n');
			void propose(line.slice(8)).then(
				(a) => process.stdout.write(`answer: ${a.replaceAll('\n', '\r\n')}\r\n`),
				(e) => process.stdout.write(`answer error: ${e}\r\n`)
			);
		}
		else {
			transcript('user', line);
			process.stdout.write(`you said: ${line}\r\n`);
		}
		line = '';
	}
});

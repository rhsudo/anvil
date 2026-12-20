// Pair's extension: only web_search and web_fetch, their schemas, the exact socket hello/response handling and
// refusal/closed handling (run by `cd packages/web && npm test`; not installed with the extension).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:net';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { register } from './anvil-pair.ts';

type Tool = {
	name: string;
	label?: string;
	description?: string;
	parameters: { type: string; properties: Record<string, unknown>; required?: string[] };
	execute(id: string, params: Record<string, unknown>): Promise<{ content: { type: string; text: string }[] }>;
};

function fakePi(): { pi: never; tools: Tool[]; mcp: number } {
	const tools: Tool[] = [];
	let mcp = 0;
	const pi = {
		registerTool: (t: Tool) => tools.push(t),
		registerMcpServer: () => mcp++,
	};
	return { pi: pi as never, tools, mcp };
}

/** A temporary Unix socket answering one line per connection with `reply`. */
async function socketWith(reply: (hello: Record<string, unknown>) => unknown): Promise<{ socket: string; hellos: Record<string, unknown>[]; close(): Promise<void> }> {
	const dir = mkdtempSync(join(tmpdir(), 'anvil-pair-'));
	const socket = join(dir, 'pair.sock');
	const hellos: Record<string, unknown>[] = [];
	const server = createServer((conn) => {
		let buf = '';
		conn.setEncoding('utf8');
		conn.on('data', (chunk: string) => {
			buf += chunk;
			const end = buf.indexOf('\n');
			if (end < 0) return;
			const hello = JSON.parse(buf.slice(0, end)) as Record<string, unknown>;
			hellos.push(hello);
			conn.end(JSON.stringify(reply(hello)) + '\n');
		});
	});
	await new Promise<void>((resolve) => server.listen(socket, resolve));
	return { socket, hellos, close: () => new Promise<void>((resolve) => server.close(() => resolve())) };
}

test('registers exactly web_search and web_fetch with their schemas and no MCP servers', () => {
	const { pi, tools, mcp } = fakePi();
	register(pi, '/tmp/unused.sock');
	assert.deepEqual(tools.map((t) => t.name), ['web_search', 'web_fetch']);
	assert.equal(mcp, 0);
	assert.deepEqual(tools[0].parameters.properties, { query: { type: 'string', description: 'The search query.' } });
	assert.deepEqual(tools[0].parameters.required, ['query']);
	assert.deepEqual(tools[1].parameters.properties, { url: { type: 'string', description: 'The http(s) URL to fetch.' } });
	assert.deepEqual(tools[1].parameters.required, ['url']);
});

test('each tool sends the exact pair hello and returns Anvil text', async () => {
	const s = await socketWith((hello) => ({ text: `answer for ${JSON.stringify((hello.input as { tool: string }).tool)}` }));
	process.env.ANVIL_PAIR_TOKEN = 'pair-secret-token';
	process.env.ANVIL_SESSION = 'pair-chat-1';
	try {
		const { pi, tools } = fakePi();
		register(pi, s.socket);
		const out = await tools[0].execute('1', { query: 'rust std' });
		assert.deepEqual(out.content, [{ type: 'text', text: 'answer for "web_search"' }]);
		assert.deepEqual(s.hellos[0], {
			kind: 'pair',
			token: 'pair-secret-token',
			session: 'pair-chat-1',
			input: { tool: 'web_search', args: { query: 'rust std' } },
		});
		await tools[1].execute('2', { url: 'https://example.com/a' });
		assert.deepEqual(s.hellos[1], {
			kind: 'pair',
			token: 'pair-secret-token',
			session: 'pair-chat-1',
			input: { tool: 'web_fetch', args: { url: 'https://example.com/a' } },
		});
		// The token is in the hello only, never in a tool result.
		for (const r of [out, await tools[1].execute('3', { url: 'https://example.com/a' })])
			assert.doesNotMatch(JSON.stringify(r), /pair-secret-token/);
	} finally {
		delete process.env.ANVIL_PAIR_TOKEN;
		delete process.env.ANVIL_SESSION;
		await s.close();
	}
});

test('a refusal comes back as plain text, not a throw', async () => {
	const s = await socketWith(() => ({ error: 'Refused: pair fetch budget spent (0 left).' }));
	try {
		const { pi, tools } = fakePi();
		register(pi, s.socket);
		const out = await tools[1].execute('1', { url: 'https://example.com/a' });
		assert.deepEqual(out.content, [{ type: 'text', text: 'Refused: pair fetch budget spent (0 left).' }]);
	} finally {
		await s.close();
	}
});

test('a closed socket comes back as an error line, not a throw', async () => {
	const dir = mkdtempSync(join(tmpdir(), 'anvil-pair-closed-'));
	const { pi, tools } = fakePi();
	register(pi, join(dir, 'missing.sock'));
	const out = await tools[0].execute('1', { query: 'x' });
	assert.match(out.content[0].text, /Anvil could not be reached/);
});

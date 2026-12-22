// The research extension's reading of ANVIL_RESEARCH_MCP (run by `cd packages/web && npm test`; not installed with the
// extension): a steered work session registers the servers Anvil passed, and anything else registers none.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import register, { servers } from './anvil-research.ts';

test('the servers Anvil passed are registered by name', () => {
	const got: [string, unknown][] = [];
	process.env.ANVIL_RESEARCH_MCP = JSON.stringify({ 'sift-agent': { command: 'sift-agent', args: ['serve'] } });
	register({ registerMcpServer: (name: string, config: unknown) => got.push([name, config]) } as never);
	delete process.env.ANVIL_RESEARCH_MCP;
	assert.deepEqual(got, [['sift-agent', { command: 'sift-agent', args: ['serve'] }]]);
});

test('missing, unreadable or not an object: none', () => {
	assert.deepEqual(servers(undefined), []);
	assert.deepEqual(servers('{'), []);
	assert.deepEqual(servers('[1]'), []);
});

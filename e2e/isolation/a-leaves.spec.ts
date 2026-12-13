// Probe for e2e/anvil.ts (scripts/e2e-isolation.test.sh, issue ee9eb70d): this file adds a repository, then times out
// before any cleanup; the test after it here, and the next file, must start on a server without it.
import { execFileSync } from 'node:child_process';
import { expect, test } from '../anvil.ts';
import { scratch } from '../scratch.ts';

const repos = async (request: import('@playwright/test').APIRequestContext) =>
	(await (await request.post('/api/anvil.v1.LocalService/GetLocal', { data: {} })).json()).repos ?? [];

test('adds a repository, then times out', async ({ request }) => {
	test.setTimeout(3_000);
	const dir = scratch('probe-');
	execFileSync('git', ['init', '-q'], { cwd: dir });
	expect((await request.post('/api/anvil.v1.LocalService/AddRepo', { data: { path: dir } })).ok()).toBe(true);
	expect(await repos(request)).toHaveLength(1);
	await new Promise(() => {});
});

test('the next test in the file starts clean', async ({ request }) => {
	expect(await repos(request)).toEqual([]);
});

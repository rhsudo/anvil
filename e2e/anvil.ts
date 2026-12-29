// One Anvil per spec file (issue ee9eb70d): each file starts on a fresh server, database and data folder, so nothing a
// file leaves behind (sessions, threads, goals, settings) reaches the next. Playwright restarts its worker after a
// failure; the new worker starts a fresh server too, so a timed-out test can't leak into the rest of its file either.
// Specs import `test` and `expect` from here, not from '@playwright/test'.
import './in-container.ts';
import { test as base, expect, type Page } from '@playwright/test';
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const root = join(import.meta.dirname, '..');
const pin = JSON.parse(readFileSync(join(root, 'packages/workbench/server.json'), 'utf8')) as { vscode: { version: string } };
const binary = join(process.env.CARGO_TARGET_DIR ?? join(root, 'target'), 'debug/anvil');

type Cookie = { name: string; value: string; domain: string; path: string; expires: number; httpOnly: boolean; secure: boolean; sameSite: 'Strict' | 'Lax' | 'None' };
type Server = { file: string; url: string; data: string; process: ChildProcess; cookie: Cookie; extra: Record<string, string> };
let current: Server | undefined;

export const PASSWORD = 'correct-horse-7c1f';

/** `anvil access …` on this file's Anvil: what it says. Root's alone, as the tests' container is. */
export function access(command: 'password' | 'on' | 'off' | 'ticket', password = PASSWORD, data = current?.data ?? ''): string {
	return execFileSync(binary, ['access', command, '--db', join(data, 'anvil.db')], { input: command === 'password' ? `${password}\n` : '', encoding: 'utf8' }).trim();
}

/** Sets the password, turns browser access on and signs a browser in, as the password page's form does. */
async function turnOn(url: string, data: string): Promise<Cookie> {
	access('password', PASSWORD, data);
	access('on', PASSWORD, data);
	return cookieFrom(await fetch(`${url}/sign-in`, { method: 'POST', body: new URLSearchParams({ password: PASSWORD }), redirect: 'manual' }));
}

/** The cookie a sign-in or a ticket's trade answers with. */
export function cookieFrom(response: Response): Cookie {
	const [, name, value] = /^([^=]+)=([^;]+)/.exec(response.headers.get('set-cookie') ?? '') ?? [];
	if (!name || !value) throw new Error(`Anvil gave no cookie (${response.status})`);
	return { name, value, domain: new URL(response.url).hostname, path: '/', expires: -1, httpOnly: true, secure: false, sameSite: 'Lax' };
}

/** The page's live streams go over HTTP, where `page.route` sees them: a refused WebSocket falls back to it. Before `goto`. */
export const streamsOverHttp = (page: Page) => page.routeWebSocket(/\/stream\//, (ws) => ws.close());

/** The sign-in as a `Cookie` header, for a request a test sends outside Playwright's browsers and request clients. */
export const cookieHeader = () => `${current?.cookie.name}=${current?.cookie.value}`;

/** A port no one listens on now: the OS picks it. */
function freePort(): Promise<number> {
	return new Promise((resolve, reject) => {
		const s = createServer();
		s.once('error', reject);
		s.listen(0, '127.0.0.1', () => {
			const { port } = s.address() as { port: number };
			s.close(() => resolve(port));
		});
	});
}

/** `before`: the server this one follows, on its address and data. */
async function start(file: string, extra: Record<string, string>, before?: Server): Promise<Server> {
	const data = before?.data ?? mkdtempSync(join(tmpdir(), 'anvil-e2e-'));
	// Scratch repositories, the pty socket and the workbench's data live here, removed with the server.
	process.env.ANVIL_E2E_DATA = data;
	const pi = join(data, 'pi');
	mkdirSync(pi, { recursive: true });
	copyFileSync(join(root, 'tests/fake-pi/models.json'), join(pi, 'models.json'));
	const addr = before ? new URL(before.url).host : `127.0.0.1:${await freePort()}`;
	const log = openSync(join(data, 'server.log'), 'a');
	// Run from inside an Anvil session, the server would inherit that session's variables, and its sessions would reach
	// the outer Anvil, which refuses their token. The same list as crates/server/src/local/goals/group.rs (bug 02960539).
	const env = { ...process.env };
	for (const v of ['ANVIL_SESSION', 'ANVIL_MCP_TOKEN', 'CLAUDE_CONFIG_DIR', 'PI_CODING_AGENT_DIR', 'MCP_TOOL_TIMEOUT']) delete env[v];
	const child = spawn(binary, [], {
		stdio: ['ignore', log, log],
		// pi is the fake (tests/fake-pi), never the real one. No session tool installs: they fetch from the network,
		// and the sessions here run a fake CLI.
		env: {
			...env,
			ANVIL_SESSION_TOOLS: 'off',
			ANVIL_ADDR: addr,
			ANVIL_DB: join(data, 'anvil.db'),
			ANVIL_PI: join(root, 'tests/fake-pi/fake-pi.mjs'),
			ANVIL_PI_DIR: pi,
			ANVIL_WORKBENCH_SERVER: join(root, 'target/workbench-server', pin.vscode.version),
			...extra
		}
	});
	const url = `http://${addr}`;
	const until = Date.now() + 60_000;
	for (;;) {
		if (child.exitCode !== null) throw new Error(`Anvil exited (${child.exitCode}) before it was ready: ${readFileSync(join(data, 'server.log'), 'utf8').slice(-2000)}`);
		if (Date.now() > until) throw new Error('Anvil was not ready within 60s');
		// Any answer: with browser access off, as it starts, this one is a refusal.
		if (await fetch(`${url}/api/health`).then(() => true, () => false)) break;
		await new Promise((r) => setTimeout(r, 50));
	}
	return { file, url, data, process: child, cookie: before?.cookie ?? (await turnOn(url, data)), extra };
}

/** SIGTERM, so Anvil stops its workbench server (its own process group) before it exits; SIGKILL after 10s. */
async function stop(s: Server) {
	await end(s);
	rmSync(s.data, { recursive: true, force: true });
}

async function end(s: Server) {
	if (s.process.exitCode === null) {
		const exited = new Promise((r) => s.process.once('exit', r));
		s.process.kill('SIGTERM');
		const killed = setTimeout(() => s.process.kill('SIGKILL'), 10_000);
		await exited;
		clearTimeout(killed);
	}
}

/** Restarts this file's Anvil, as the reader's own is: its sessions go on. `away` runs while it is down. */
export async function restart(away: () => Promise<void>) {
	const before = current!;
	await end(before);
	await away();
	current = await start(before.file, before.extra, before);
}

// A worker killed outright still takes its server with it.
process.on('exit', () => current?.process.kill('SIGKILL'));

export const test = base.extend<{ anvil: string; serverEnv: Record<string, string> }, { anvilWorker: void }>({
	// Variables a spec file adds to its server's environment (`test.use({ serverEnv })`), set when the server starts.
	serverEnv: [{}, { option: true }],
	// The worker's last server stops with the worker.
	anvilWorker: [
		async ({}, use) => {
			await use();
			if (current) await stop(current);
			current = undefined;
		},
		{ scope: 'worker', auto: true }
	],
	// This file's server, started by its first test.
	anvil: [
		async ({ serverEnv }, use, info) => {
			if (current?.file !== info.file) {
				if (current) await stop(current);
				current = undefined;
				current = await start(info.file, serverEnv);
			}
			await use(current.url);
			// A failed test keeps its server's output so far (CI prints it with the error context).
			if (info.status !== info.expectedStatus) copyFileSync(join(current.data, 'server.log'), info.outputPath('server.log'));
		},
		{ auto: true, timeout: 90_000 }
	],
	baseURL: async ({ anvil }, use) => use(anvil),
	// Signed in: every context and request client of a test, `browser.newContext` too.
	storageState: async ({ anvil }, use) => {
		if (current?.url !== anvil) throw new Error('no Anvil runs for this file');
		// A test before may have ended the sign-in, on purpose.
		if (!(await fetch(`${anvil}/api/health`, { headers: { cookie: cookieHeader() } })).ok) current.cookie = await turnOn(anvil, current.data);
		await use({ cookies: [current.cookie], origins: [] });
	}
});

export { expect };

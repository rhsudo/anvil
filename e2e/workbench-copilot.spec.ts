// VS Code's chat in the workbench on the reader's own models: Microsoft's MIT Copilot, built by scripts/build-copilot.sh.
// The model is a fake on this machine, and a recorder notes every address the workbench's server opens.
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { FrameLocator, Page } from '@playwright/test';
import { expect, restart, test } from './anvil.ts';
import { installExtension, openWorkbench, repo, uninstallExtension } from './workbench.ts';

const root = join(import.meta.dirname, '..');
const { vscode } = JSON.parse(readFileSync(join(root, 'packages/workbench/server.json'), 'utf8')) as { vscode: { version: string } };

// The workbench's server as it ships, by links, but its command loads the recorder into every node process it starts.
const own = mkdtempSync(join(tmpdir(), 'anvil-copilot-'));
const home = join(own, 'home');
const opened = join(own, 'opened.log');
{
	const real = join(root, 'target/workbench-server', vscode.version);
	const server = join(own, 'server');
	mkdirSync(join(server, 'bin'), { recursive: true });
	mkdirSync(home);
	writeFileSync(opened, '');
	for (const name of readdirSync(real).filter((n) => n !== 'bin')) symlinkSync(join(real, name), join(server, name));
	const recorder = join(own, 'recorder.cjs');
	writeFileSync(
		recorder,
		`const net = require('net'), dns = require('dns'), fs = require('fs'), processes = require('child_process');
const note = (host) => fs.appendFileSync(${JSON.stringify(opened)}, host + '\\n');
const { connect } = net.Socket.prototype;
net.Socket.prototype.connect = function (...args) {
	const to = Array.isArray(args[0]) ? args[0][0] : args[0];
	if (to?.port) note(\`\${to.host ?? 'localhost'}:\${to.port}\`);
	return connect.apply(this, args);
};
const { lookup } = dns;
dns.lookup = function (host, ...rest) { note(host); return lookup.call(this, host, ...rest); };
// VS Code drops NODE_OPTIONS from the extension host's environment and names its flags: handed on here.
const { fork } = processes;
processes.fork = (file, args, options) => fork(file, args, { ...options, execArgv: [...(options?.execArgv ?? []), '--require', __filename] });
require('module').syncBuiltinESMExports();`
	);
	const start = readFileSync(join(real, 'bin/code-server-oss'), 'utf8');
	const bin = join(server, 'bin/code-server-oss');
	const launch = '"$ROOT/node" ${INSPECT:-}';
	if (!start.includes(launch)) throw new Error('the server starts another way: the recorder would hear nothing');
	writeFileSync(bin, start.replace(launch, () => `"$ROOT/node" --require ${recorder}`));
	chmodSync(bin, 0o755);
	test.use({ serverEnv: { ANVIL_WORKBENCH_SERVER: server, HOME: home } });
}

/** What the model server was asked: over which API, with which key. */
const asked: { path: string; key: string; text: string }[] = [];
const model = createServer((req, res) => {
	let raw = '';
	req.on('data', (d) => (raw += d)).on('end', () => {
		const path = req.url ?? '';
		asked.push({ path, key: String(req.headers['x-api-key'] ?? req.headers.authorization ?? ''), text: raw });
		res.writeHead(200, { 'content-type': 'text/event-stream' });
		if (path.endsWith('/messages')) {
			const send = (type: string, data: object) => res.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
			send('message_start', { message: { id: 'm', type: 'message', role: 'assistant', model: 'fake', content: [], stop_reason: null, usage: { input_tokens: 1, output_tokens: 1 } } });
			send('content_block_start', { index: 0, content_block: { type: 'text', text: '' } });
			send('content_block_delta', { index: 0, delta: { type: 'text_delta', text: 'Said over Messages' } });
			send('content_block_stop', { index: 0 });
			send('message_delta', { delta: { stop_reason: 'end_turn' }, usage: { output_tokens: 5 } });
			send('message_stop', {});
		} else {
			const send = (choice: object) => res.write(`data: ${JSON.stringify({ id: 'c', object: 'chat.completion.chunk', created: 1, model: 'fake', choices: [{ index: 0, ...choice }] })}\n\n`);
			send({ delta: { role: 'assistant', content: 'Said over Chat Completions' }, finish_reason: null });
			send({ delta: {}, finish_reason: 'stop' });
			res.write('data: [DONE]\n\n');
		}
		res.end();
	});
});
let at = '';
test.setTimeout(120_000);
test.beforeAll(async () => {
	await new Promise<void>((listening) => model.listen(0, '127.0.0.1', listening));
	at = `http://127.0.0.1:${(model.address() as AddressInfo).port}`;
});
test.afterAll(() => {
	model.closeAllConnections();
	model.close();
	rmSync(own, { recursive: true, force: true });
});


test.beforeEach(({ page }) => page.setDefaultTimeout(15_000));

const data = () => process.env.ANVIL_E2E_DATA ?? '';
const userData = (...path: string[]) => join(data(), 'workbench/user', ...path);
type Api = 'messages' | 'chat-completions';
const SAID: Record<Api, string> = { messages: 'Said over Messages', 'chat-completions': 'Said over Chat Completions' };

/** The reader's list of models, as VS Code writes it: one Custom Endpoint entry, or none. */
function models(api?: Api) {
	const entry = {
		name: 'Mine',
		vendor: 'customendpoint',
		// As VS Code writes it: the key itself is in its secret store.
		apiKey: '${input:chat.lm.secret.e2e}',
		apiType: api,
		models: [{ id: 'fake', name: 'Fake', url: at, toolCalling: true, vision: false, maxInputTokens: 100_000, maxOutputTokens: 4000 }]
	};
	mkdirSync(userData('User'), { recursive: true });
	mkdirSync(userData('secrets'), { recursive: true });
	writeFileSync(userData('secrets/chat.lm.secret.e2e.secret'), 'key-from-store');
	writeFileSync(userData('User/chatLanguageModels.json'), JSON.stringify(api ? [entry] : []));
}

const chat = (wb: FrameLocator) => wb.locator('.chat-viewpane');
/** The popup on highlighted code. */
const popup = (wb: FrameLocator) => wb.locator('.inline-chat-content-widget');

/** Runs a command that is there only once the extension has started. */
const run = (page: Page, wb: FrameLocator, name: string) =>
	expect(async () => {
		await page.keyboard.press('Escape');
		await page.keyboard.press('F1');
		await wb.locator('.quick-input-widget input').fill(`>${name}`);
		await wb.locator('.quick-input-list .monaco-list-row', { hasText: name }).first().click({ timeout: 1000 });
	}).toPass({ timeout: 30_000 });

async function ask(page: Page, wb: FrameLocator, question: string) {
	await run(page, wb, 'Chat: Open Chat');
	// The box has picked its model: a question sent in the moment before goes out without one, and fails.
	await expect(chat(wb).getByRole('button', { name: 'Models, Fake' })).toBeVisible({ timeout: 30_000 });
	// After a reload the box names the model it remembers while Copilot still starts: Enter does nothing yet, or the box is
	// drawn anew and empty.
	await expect(async () => {
		await chat(wb).locator('.interactive-input-part .monaco-editor').first().click({ timeout: 1000 });
		await page.keyboard.press('ControlOrMeta+a');
		await page.keyboard.type(question);
		await page.keyboard.press('Enter');
		await expect(chat(wb).locator('.interactive-request', { hasText: question })).toBeVisible({ timeout: 3000 });
	}).toPass({ timeout: 30_000 });
}

async function highlight(page: Page, wb: FrameLocator) {
	await wb.getByRole('treeitem', { name: 'README.md' }).dblclick();
	const lines = wb.locator('.editor-instance .view-lines');
	await expect(lines).toContainText('Hello');
	await lines.click();
	await page.keyboard.press('ControlOrMeta+a');
}

// The first model answers only once the extension has started.
const ANSWER = { timeout: 30_000 };

test('Copilot is there without a GitHub sign-in', async ({ page }) => {
	const wb = await openWorkbench(page, repo());
	// The list's entry for any endpoint comes from the bundled extension: nothing was installed.
	await run(page, wb, 'Chat: Manage Language Models');
	await wb.getByRole('button', { name: /Add Models/ }).first().click();
	await expect(wb.getByRole('menuitem', { name: 'Custom Endpoint' })).toBeVisible();
	await page.keyboard.press('Escape');
	await page.keyboard.press('Escape');
	// Nowhere on the page, the status bar and the account menu included, and no command offers it.
	await wb.locator('.titlebar-container').getByRole('button', { name: /Accounts/ }).click();
	await expect(wb.getByRole('menu')).toBeVisible();
	await expect(wb.locator('body')).not.toContainText(/sign in|github/i);
	await page.keyboard.press('Escape');
	await expect(wb.locator('.statusbar').getByRole('button', { name: /Copilot/ })).toHaveCount(0);
	await page.keyboard.press('F1');
	for (const words of ['Sign in to use', 'Use AI Features with Copilot']) {
		await wb.locator('.quick-input-widget input').fill(`>${words}`);
		// Longer than the list takes to offer a command it has.
		await page.waitForTimeout(2000);
		await expect(wb.locator('.quick-input-list')).toBeVisible();
		await expect(wb.locator('.quick-input-list')).not.toContainText(words);
	}
});

test('with no model, only the ways to add one show', async ({ page }) => {
	models();
	const wb = await openWorkbench(page, repo());
	await highlight(page, wb);
	// As long as the popup takes with a model (the next test), and more.
	await page.waitForTimeout(3000);
	await expect(popup(wb)).toHaveCount(0);
	await expect(chat(wb), 'the chat opens only when asked').toBeHidden();

	await run(page, wb, 'Chat: Open Chat');
	await expect(chat(wb)).toContainText('Add a model to chat');
	await expect(chat(wb).locator('.interactive-input-part').first()).toBeHidden();
	await chat(wb).getByRole('button', { name: 'Add a Model' }).click();
	await expect(wb.getByRole('button', { name: /Add Models/ }).first()).toBeVisible();
});

test('a Custom Endpoint entry works, over Messages and over Chat Completions', async ({ page }) => {
	const dir = repo();
	for (const api of ['messages', 'chat-completions'] as const) {
		models(api);
		asked.length = 0;
		const wb = await openWorkbench(page, dir);
		await highlight(page, wb);
		await expect(popup(wb)).toBeVisible();
		await ask(page, wb, 'What is this?');
		await expect(chat(wb)).toContainText(SAID[api], ANSWER);
		// The chat's question and the small requests that follow it, all to the reader's server with their key.
		expect(asked.some((a) => a.text.includes('What is this?'))).toBe(true);
		for (const a of asked) {
			expect(a.path).toMatch(api === 'messages' ? /\/messages$/ : /\/chat\/completions$/);
			expect(a.key).toContain('key-from-store');
		}
	}
});

test('a model and its key survive a reload and a restart', async ({ page }) => {
	models();
	const dir = repo();
	let wb = await openWorkbench(page, dir);
	// Added as the reader does: a name, a key, the API, then the model in the list's own file.
	await run(page, wb, 'Chat: Manage Language Models');
	await wb.getByRole('button', { name: /Add Models/ }).first().click();
	await wb.getByRole('menuitem', { name: 'Custom Endpoint' }).hover();
	await page.keyboard.press('Enter');
	const input = wb.locator('.quick-input-widget input').last();
	const step = (text: string) => expect(wb.locator('.quick-input-widget')).toContainText(text);
	await step('Group Name');
	await input.fill('Typed');
	await page.keyboard.press('Enter');
	await step('API Key');
	await input.fill('sk-typed-by-reader');
	await page.keyboard.press('Enter');
	await wb.locator('.quick-input-list .monaco-list-row', { hasText: 'messages' }).click();
	await expect(wb.locator('.editor-instance .view-lines').last()).toContainText('customendpoint');
	for (const text of ['fake', 'Fake', at]) {
		await page.keyboard.insertText(text);
		await page.keyboard.press('Tab');
	}
	const list = () => readFileSync(userData('User/chatLanguageModels.json'), 'utf8');
	await expect.poll(list).toContain(at);
	expect(list()).not.toContain('sk-typed');

	// In a file of its owner's alone; nowhere else in Anvil's data, its database and log included.
	const holding = execFileSync('grep', ['-rl', 'sk-typed-by-reader', data()], { encoding: 'utf8' }).trim().split('\n');
	expect(holding).toHaveLength(1);
	expect(holding[0]).toContain(userData('secrets'));
	expect(statSync(holding[0]).mode & 0o777).toBe(0o600);

	for (const away of [() => Promise.resolve(), () => restart(() => Promise.resolve())]) {
		await away();
		asked.length = 0;
		wb = await openWorkbench(page, dir);
		await ask(page, wb, 'Still there?');
		await expect(chat(wb)).toContainText(SAID.messages, ANSWER);
		expect(asked[0].key).toContain('sk-typed-by-reader');
	}
});

test('only the model server is contacted, and only after a question', async ({ page }) => {
	const outside = () => readFileSync(opened, 'utf8').split('\n').filter(Boolean);
	// The recorder hears an extension that calls out, or its silence below would mean nothing.
	installExtension({
		'package.json': JSON.stringify({
			name: 'calls-out',
			publisher: 'anvil-test',
			version: '1.0.0',
			engines: { vscode: '^1.80.0' },
			main: './main.js',
			contributes: { commands: [{ command: 'callsOut.go', title: 'E2E Call Out' }] }
		}),
		'main.js': "exports.activate = (c) => c.subscriptions.push(require('vscode').commands.registerCommand('callsOut.go', () => fetch('http://elsewhere.invalid/').catch(() => {})));"
	});
	const offsite: string[] = [];
	page.on('request', (r) => {
		const { hostname, protocol } = new URL(r.url());
		if (protocol.startsWith('http') && hostname !== '127.0.0.1') offsite.push(r.url());
	});
	models('messages');
	asked.length = 0;
	const wb = await openWorkbench(page, repo());
	await run(page, wb, 'E2E Call Out');
	await expect.poll(outside).toContain('elsewhere.invalid');
	uninstallExtension('anvil-test.calls-out');
	writeFileSync(opened, '');

	const fresh = await openWorkbench(page, repo());
	await highlight(page, fresh);
	await expect(popup(fresh)).toBeVisible();
	await run(page, fresh, 'Chat: Open Chat');
	await page.waitForTimeout(20_000);
	expect(asked).toEqual([]);
	expect(outside()).toEqual([]);

	await ask(page, fresh, 'What is this?');
	await expect(chat(fresh)).toContainText(SAID.messages, ANSWER);
	await page.waitForTimeout(3000);
	const { host, hostname } = new URL(at);
	expect(outside()).toContain(host);
	expect(outside().filter((o) => o !== host && o !== hostname)).toEqual([]);
	expect(offsite).toEqual([]);
});

test('no agent host runs with the chat open, and nothing is written in ~/.copilot', async ({ page }) => {
	models('messages');
	const wb = await openWorkbench(page, repo());
	await ask(page, wb, 'What is this?');
	await expect(chat(wb)).toContainText(SAID.messages, ANSWER);
	const processes = execFileSync('ps', ['-eo', 'args'], { encoding: 'utf8' });
	expect(processes).toContain('--type=extensionHost');
	expect(processes).not.toMatch(/--type=agentHost|@github\/copilot/);
	expect(existsSync(join(home, '.copilot'))).toBe(false);
});

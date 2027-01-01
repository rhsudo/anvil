// VS Code's chat in the workbench on the reader's own models: Microsoft's MIT Copilot, built by scripts/build-copilot.sh.
// The model is a fake on this machine, and a recorder notes every address the workbench's server opens.
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { execFileSync, spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { FrameLocator, Page } from '@playwright/test';
import { expect, restart, test } from './anvil.ts';
import { installExtension, inWebKit, openWorkbench, repo, uninstallExtension } from './workbench.ts';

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
type Call = { tool: string; input: object };
/** What the model says next to a request that offers it tools (over Messages): some text, a tool it calls, or text it
 * never ends (`open`). With nothing here, and to the small requests beside a question (a title), it says `SAID`. */
const next: (string | Call | { open: string })[] = [];
/** The requests it was still answering when the other side hung up. */
let hungUp = 0;
const model = createServer((req, res) => {
	let raw = '';
	req.on('data', (d) => (raw += d)).on('end', () => {
		const path = req.url ?? '';
		asked.push({ path, key: String(req.headers['x-api-key'] ?? req.headers.authorization ?? ''), text: raw });
		res.writeHead(200, { 'content-type': 'text/event-stream' });
		if (path.endsWith('/messages')) {
			const send = (type: string, data: object) => res.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
			send('message_start', { message: { id: 'm', type: 'message', role: 'assistant', model: 'fake', content: [], stop_reason: null, usage: { input_tokens: 1, output_tokens: 1 } } });
			const reply = ((JSON.parse(raw) as { tools?: object[] }).tools?.length ? next.shift() : undefined) ?? SAID.messages;
			const call = typeof reply !== 'string' && 'tool' in reply ? reply : undefined;
			const text = typeof reply === 'string' ? reply : 'open' in reply ? reply.open : '';
			send('content_block_start', { index: 0, content_block: call ? { type: 'tool_use', id: `call${asked.length}`, name: call.tool, input: {} } : { type: 'text', text: '' } });
			send('content_block_delta', { index: 0, delta: call ? { type: 'input_json_delta', partial_json: JSON.stringify(call.input) } : { type: 'text_delta', text } });
			if (typeof reply !== 'string' && 'open' in reply) return void res.on('close', () => hungUp++);
			send('content_block_stop', { index: 0 });
			send('message_delta', { delta: { stop_reason: call ? 'tool_use' : 'end_turn' }, usage: { output_tokens: 5 } });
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

/** Playwright's WebKit says it is a Mac on Linux too, and VS Code takes a Mac's keys there. */
const selectAll = (page: Page) => page.keyboard.press(page.context().browser()?.browserType().name() === 'webkit' ? 'Meta+a' : 'ControlOrMeta+a');

/** Runs a command that is there only once the extension has started. */
const run = (page: Page, wb: FrameLocator, name: string) =>
	expect(async () => {
		await page.keyboard.press('Escape');
		await page.keyboard.press('F1');
		// Shown before it has the focus: what is filled in then can land in the open editor.
		await expect(wb.locator('.quick-input-widget input')).toBeFocused({ timeout: 1000 });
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
		await selectAll(page);
		await page.keyboard.type(question);
		await page.keyboard.press('Enter');
		// VS Code can draw one question twice.
		await expect(chat(wb).locator('.interactive-request', { hasText: question }).filter({ visible: true }).first()).toBeVisible({ timeout: 3000 });
	}).toPass({ timeout: 30_000 });
}

async function highlight(page: Page, wb: FrameLocator) {
	await wb.getByRole('treeitem', { name: 'README.md' }).dblclick();
	const lines = wb.locator('.editor-instance .view-lines');
	await expect(lines).toContainText('Hello');
	await lines.click();
	await selectAll(page);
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

test('highlighted code gets an answer, and a change with Keep and Undo', async ({ page }) => {
	models('messages');
	// The editor's own save comes this late: what is on disk sooner, the change put there.
	const AUTOSAVE = 10_000;
	writeFileSync(userData('User/settings.json'), JSON.stringify({ 'files.autoSave': 'afterDelay', 'files.autoSaveDelay': AUTOSAVE }));
	const dir = repo();
	const file = join(dir, 'README.md');
	const onDisk = () => readFileSync(file, 'utf8');
	const wb = await openWorkbench(page, dir);
	const box = wb.locator('.editor-instance .zone-widget', { has: page.locator('.inline-chat') });
	const lines = wb.locator('.editor-instance .view-lines:not(.line-delete)').first();
	const old = wb.locator('.editor-instance .line-delete');
	const change = async (request: string, ...said: typeof next) => {
		next.push(...said);
		await popup(wb).getByRole('button', { name: /Ask for Edits/ }).click();
		await expect(box.getByRole('button', { name: 'Models, Fake' })).toBeVisible();
		await page.keyboard.type(request);
		await page.keyboard.press('Enter');
	};
	const edit = (oldString: string, newString: string) => ({ tool: 'replace_string_in_file', input: { filePath: file, oldString, newString } });

	await highlight(page, wb);
	asked.length = 0;
	await change('What is this?', 'It is a heading.');
	await expect(box).toContainText('It is a heading.', ANSWER);
	expect(asked.some((a) => a.text.includes('What is this?') && a.text.includes('# Hello from the workbench'))).toBe(true);
	expect(onDisk()).toBe('# Hello from the workbench\n');
	await box.getByRole('button', { name: /^Close/ }).click();

	const goodbye = async () => {
		await highlight(page, wb);
		await change('Say goodbye', edit('# Hello from the workbench', '# Goodbye'));
		await expect(lines).toContainText('Goodbye', ANSWER);
		await expect(old).toContainText('Hello');
		await expect.poll(onDisk).toBe('# Goodbye\n');
	};
	const undone = async (timeout: number) => {
		await expect(old).toHaveCount(0);
		await expect(lines).toContainText('Hello');
		await expect.poll(onDisk, { timeout }).toBe('# Hello from the workbench\n');
	};
	await goodbye();
	// The diff's own Undo, on hover, leaves the save to the editor; the box's cross undoes and saves.
	await lines.getByText('Goodbye').hover();
	await wb.locator('.chat-diff-change-content-widget').getByRole('button', { name: /^Undo/ }).click();
	await undone(AUTOSAVE * 2);
	await goodbye();
	await box.getByRole('button', { name: /^Close/ }).click();
	await undone(AUTOSAVE / 2);

	await goodbye();
	await box.getByRole('button', { name: /^Keep/ }).click();
	await expect(old).toHaveCount(0);
	await expect(lines).toContainText('Goodbye');
	// Kept for good: no later save brings the old code back.
	await page.waitForTimeout(AUTOSAVE);
	expect(onDisk()).toBe('# Goodbye\n');
	rmSync(userData('User/settings.json'));
});

/** A question's own requests: they offer the model tools, the small ones beside it don't. */
const offered = (request: { text: string }) => ((JSON.parse(request.text) as { tools?: { name: string }[] }).tools ?? []).map((t) => t.name);

test('the chat answers with files and a selection, and Stop ends it', async ({ page }) => {
	models('messages');
	const dir = repo();
	writeFileSync(join(dir, 'notes.md'), 'Words of the attached file\n');
	const wb = await openWorkbench(page, dir);
	const attached = chat(wb).locator('.interactive-input-part .chat-attached-context');
	await highlight(page, wb);
	await popup(wb).getByRole('button', { name: 'Add Selection to Chat' }).click();
	await expect(attached).toContainText('README.md:1-2');
	await chat(wb).getByRole('button', { name: /^Add Context/ }).click();
	await wb.locator('.quick-input-widget input').fill('notes');
	await wb.locator('.quick-input-list .monaco-list-row', { hasText: 'notes.md' }).click();
	await expect(attached).toContainText('notes.md');

	const sent = (question: string) => asked.find((a) => a.text.includes(question) && offered(a).length)?.text ?? '';
	asked.length = 0;
	next.push('The first answer');
	await ask(page, wb, 'First question');
	await expect(chat(wb)).toContainText('The first answer', ANSWER);
	expect(sent('First question')).toContain('Words of the attached file');
	expect(sent('First question')).toMatch(/Excerpt from README.md, lines 1 to 2:.{0,30}# Hello from the workbench/s);

	hungUp = 0;
	next.push({ open: 'Words without end' });
	await ask(page, wb, 'Second question');
	// The last word waits for what follows it.
	await expect(chat(wb)).toContainText('Words without', ANSWER);
	expect(sent('Second question')).toMatch(/First question.*The first answer.*Second question/s);
	expect(hungUp).toBe(0);
	await chat(wb).getByRole('button', { name: /^Cancel/ }).click();
	await expect.poll(() => hungUp).toBe(1);
	// The box takes the next question: the run is over in the chat too.
	next.push('The third answer');
	await ask(page, wb, 'Third question');
	await expect(chat(wb)).toContainText('The third answer', ANSWER);
});

/** Until the agent has its terminal: VS Code registers it some seconds after it starts, and a question sent before then
 * goes through its whole run without one (issue 69c01dc1). */
async function agentReady(page: Page, wb: FrameLocator) {
	let tries = 0;
	await expect(async () => {
		asked.length = 0;
		// Another text each time: `ask` waits to see its question, and an earlier one would do.
		await ask(page, wb, `Ready ${++tries}?`);
		await expect.poll(() => asked.some((a) => offered(a).length)).toBe(true);
		expect(asked.flatMap(offered)).toContain('run_in_terminal');
	}).toPass({ timeout: 60_000 });
}

const running = (command: string) => execFileSync('ps', ['-eo', 'args'], { encoding: 'utf8' }).split('\n').includes(command);
const terminal = (command: string): Call => ({ tool: 'run_in_terminal', input: { command, explanation: 'Runs it', goal: 'Test', mode: 'sync', isBackground: false } });

test('the agent searches, edits and runs a command, and Stop ends it', async ({ page }) => {
	models('messages');
	const dir = repo();
	const file = join(dir, 'README.md');
	const onDisk = () => readFileSync(file, 'utf8');
	const wb = await openWorkbench(page, dir);
	const allow = chat(wb).getByRole('button', { name: /^Allow/ }).first();
	const goodbye: Call = { tool: 'replace_string_in_file', input: { filePath: file, oldString: '# Hello from the workbench', newString: '# Goodbye' } };
	await agentReady(page, wb);
	next.push(
		{ tool: 'grep_search', input: { query: 'Hello', isRegexp: false } },
		{ tool: 'read_file', input: { filePath: file, startLine: 1, endLine: 2 } },
		goodbye,
		terminal('echo ran | tee ran.txt'),
		'All of it is done'
	);
	await ask(page, wb, 'Do the task');
	await expect(allow).toBeVisible(ANSWER);
	await expect(chat(wb)).toContainText('echo ran | tee ran.txt');
	expect(onDisk()).toBe('# Goodbye\n');
	await allow.click();
	await expect(chat(wb)).toContainText('All of it is done', ANSWER);
	expect(readFileSync(join(dir, 'ran.txt'), 'utf8')).toBe('ran\n');
	// What each tool gave reached the model.
	const results = asked.findLast((a) => offered(a).length)?.text ?? '';
	for (const part of ['Found 1 match in 1 file', '1:# Hello from the workbench', 'successfully edited', 'ran']) expect(results).toContain(part);
	// The finished steps fold into one line, and open.
	await chat(wb).getByText(/^Completed \d steps/).click();
	await expect(chat(wb)).toContainText('Ran echo ran | tee ran.txt');
	await chat(wb).getByText(/^Edited README.md, 2 other steps/).click();
	for (const step of ['Searched for text Hello, 1 result', 'Read README.md', /Edited\s*README.md/]) await expect(chat(wb)).toContainText(step);

	await chat(wb).getByRole('button', { name: /^Undo All/ }).click();
	await wb.getByRole('dialog').getByRole('button', { name: /^(Yes|Undo)/ }).click();
	await expect.poll(onDisk).toBe('# Hello from the workbench\n');
	next.push(goodbye, 'Done again');
	await ask(page, wb, 'Once more');
	await expect(chat(wb)).toContainText('Done again', ANSWER);
	await chat(wb).getByRole('button', { name: /^Keep All/ }).click();
	await expect(chat(wb).getByRole('button', { name: /^Undo All/ })).toHaveCount(0);
	expect(onDisk()).toBe('# Goodbye\n');

	next.push(terminal('sleep 987'));
	await ask(page, wb, 'Wait long');
	await allow.click(ANSWER);
	await expect.poll(() => running('sleep 987')).toBe(true);
	asked.length = 0;
	await chat(wb).getByRole('button', { name: /^Cancel/ }).click();
	await expect.poll(() => running('sleep 987')).toBe(false);
	// The run is over too: with its command ended, the agent would ask the model what is next within a second.
	await page.waitForTimeout(3000);
	expect(asked).toEqual([]);
	await expect(chat(wb).getByRole('button', { name: /^Cancel/ })).toHaveCount(0);
});

test('a command and a file outside the folder ask first, until allowed', async ({ page }) => {
	models('messages');
	const dir = repo();
	const outside = join(own, 'outside.txt');
	const made = join(own, 'made.txt');
	writeFileSync(outside, 'Words from outside\n');
	const wb = await openWorkbench(page, dir);
	const allow = chat(wb).getByRole('button', { name: /^Allow/ }).first();
	const read: Call = { tool: 'read_file', input: { filePath: outside, startLine: 1, endLine: 1 } };
	const write: Call = { tool: 'create_file', input: { filePath: made, content: 'made' } };
	const ran = join(dir, 'ran.txt');
	const command = terminal('echo ran > ran.txt');
	const gave = () => asked.some((a) => a.text.includes('Words from outside'));
	await agentReady(page, wb);

	// Each waits for a yes, longer than it takes to be done once it has one; "Skip" leaves it undone.
	for (const [n, call, title, done] of [
		[1, command, 'Run bash command?', () => existsSync(ran)],
		[2, read, 'outside.txt', gave],
		[3, write, 'edit files outside of your workspace', () => existsSync(made)]
	] as const) {
		for (const yes of [false, true]) {
			next.push(call, `Over ${n} ${yes}`);
			await ask(page, wb, `Do ${n} ${yes}`);
			await expect(allow).toBeVisible(ANSWER);
			await expect(chat(wb)).toContainText(title);
			await page.waitForTimeout(3000);
			expect(done(), `${title} before an answer`).toBe(false);
			await (yes ? allow : chat(wb).getByText('Skip', { exact: true }).filter({ visible: true }).first()).click();
			await expect(chat(wb)).toContainText(`Over ${n} ${yes}`, ANSWER);
			expect(done(), `${title} after ${yes ? 'yes' : 'no'}`).toBe(yes);
		}
	}

	// A new chat, so that nothing said yes to above counts.
	await run(page, wb, 'Chat: New Chat');
	await chat(wb).getByRole('button', { name: /^Permission picker, Default/ }).click();
	// The whole list: none of them lets a model approve ("Assisted permissions").
	const rows = (await wb.locator('.action-widget .monaco-list-row').allInnerTexts()).map((row) => row.split('\n')[0]);
	expect(rows).toEqual(['Default permissions', 'Allow all', 'Autopilot (Preview)', '', 'Learn more about permissions']);
	await wb.getByText('Allow all', { exact: true }).click();
	await wb.getByRole('dialog').getByRole('button', { name: 'Enable' }).click();
	await expect(chat(wb).getByRole('button', { name: /^Permission picker, Allow all/ })).toBeVisible();
	rmSync(ran);
	rmSync(made);
	asked.length = 0;
	next.push(command, read, write, 'All without asking');
	await ask(page, wb, 'Do them all');
	await expect(chat(wb)).toContainText('All without asking', ANSWER);
	expect([existsSync(ran), gave(), existsSync(made)]).toEqual([true, true, true]);
});

test("VS Code's models are copied, and each key is asked for once", async ({ page }) => {
	models();
	rmSync(userData('vscode-models-offered'), { force: true });
	const theirs = join(home, '.config/Code/User/chatLanguageModels.json');
	const model = { id: 'fake', name: 'Fake', url: at, toolCalling: true, vision: false, maxInputTokens: 100_000, maxOutputTokens: 4000 };
	const list = `// Written by VS Code and by hand
[
	${JSON.stringify({ name: 'Work', vendor: 'customendpoint', apiKey: 'sk-in-vscode', apiType: 'messages', models: [{ ...model, requestHeaders: { 'x-key': 'sk-in-header' } }] })},
	${JSON.stringify({ name: 'Home', vendor: 'customendpoint', apiKey: '${input:chat.lm.secret.abc}', apiType: 'messages', models: [{ ...model, id: 'other', name: 'Other' }] })},
]
`;
	mkdirSync(join(theirs, '..'), { recursive: true });
	writeFileSync(theirs, list);
	const dir = repo();
	const answers: string[] = [];
	page.on('response', (r) => {
		if (r.url().endsWith('/ListVsCodeModels')) void r.text().then((t) => answers.push(t));
	});
	let wb = await openWorkbench(page, dir);
	const offer = wb.locator('.notification-toast', { hasText: 'VS Code has Custom Endpoint models (Work, Home)' });
	await expect(offer).toBeVisible(ANSWER);
	await offer.getByRole('button', { name: 'Copy' }).click();
	const box = wb.locator('.quick-input-widget');
	for (const [name, key] of [['Work', 'sk-work-again'], ['Home', 'sk-home-again']]) {
		await expect(box).toContainText(`API key for "${name}"`);
		await expect(box.locator('input[type=password]')).toBeVisible();
		await box.locator('input').last().fill(key);
		await page.keyboard.press('Enter');
	}
	await expect(wb.locator('.notification-toast', { hasText: 'Copied from VS Code: Work, Home.' })).toContainText('Without their request headers');

	const copied = readFileSync(userData('User/chatLanguageModels.json'), 'utf8');
	expect((JSON.parse(copied) as { name: string }[]).map((g) => g.name)).toEqual(['Work', 'Home']);
	expect(copied).not.toContain('sk-');
	expect(answers).not.toHaveLength(0);
	expect(answers.join()).not.toMatch(/sk-in|chat.lm.secret/);
	asked.length = 0;
	await ask(page, wb, 'From VS Code?');
	await expect(chat(wb)).toContainText(SAID.messages, ANSWER);
	expect(asked[0].key).toContain('sk-work-again');

	// Once: neither offered nor asked again, though VS Code has one more by now.
	writeFileSync(theirs, list.replace('[', `[${JSON.stringify({ name: 'New', vendor: 'customendpoint', models: [model] })},`));
	const now = readFileSync(theirs);
	wb = await openWorkbench(page, dir);
	await run(page, wb, 'Chat: Open Chat');
	await page.waitForTimeout(5000);
	await expect(wb.locator('.notification-toast')).toHaveCount(0);
	// The command stays, for a list that grew.
	await run(page, wb, 'Chat: Copy Models from VS Code');
	await expect(wb.locator('.notification-toast')).toContainText('Copied from VS Code: New.');
	expect(readFileSync(theirs).equals(now)).toBe(true);
	expect(readdirSync(join(theirs, '..'))).toEqual(['chatLanguageModels.json']);
	rmSync(theirs);
});

test('in WebKit: a chat answer, a change in the box and an agent run', async ({ baseURL }) => {
	test.setTimeout(240_000);
	models('messages');
	const dir = repo();
	const file = join(dir, 'README.md');
	const edit = (oldString: string, newString: string): Call => ({ tool: 'replace_string_in_file', input: { filePath: file, oldString, newString } });
	await inWebKit(baseURL ?? '', dir, async (page, wb) => {
		page.setDefaultTimeout(15_000);
		await expect(wb.getByRole('treeitem', { name: 'README.md' })).toBeVisible({ timeout: 120_000 });
		await agentReady(page, wb);
		next.push('An answer in WebKit');
		await ask(page, wb, 'What is this?');
		await expect(chat(wb)).toContainText('An answer in WebKit', ANSWER);

		await highlight(page, wb);
		await popup(wb).getByRole('button', { name: /Ask for Edits/ }).click();
		const box = wb.locator('.editor-instance .zone-widget', { has: page.locator('.inline-chat') });
		await expect(box.getByRole('button', { name: 'Models, Fake' })).toBeVisible();
		next.push(edit('# Hello from the workbench', '# Goodbye'));
		await page.keyboard.type('Say goodbye');
		await page.keyboard.press('Enter');
		await expect(wb.locator('.editor-instance .line-delete')).toContainText('Hello', ANSWER);
		await box.getByRole('button', { name: /^Keep/ }).click();
		await expect(wb.locator('.editor-instance .line-delete')).toHaveCount(0);
		await expect.poll(() => readFileSync(file, 'utf8')).toBe('# Goodbye\n');

		next.push(edit('# Goodbye', '# From the agent'), terminal('echo ran > ran.txt'), 'The agent is done');
		await ask(page, wb, 'Do the task');
		await chat(wb).getByRole('button', { name: /^Allow/ }).first().click(ANSWER);
		await expect(chat(wb)).toContainText('The agent is done', ANSWER);
		expect(readFileSync(join(dir, 'ran.txt'), 'utf8')).toBe('ran\n');
		await chat(wb).getByRole('button', { name: /^Keep All/ }).click();
		await expect.poll(() => readFileSync(file, 'utf8')).toBe('# From the agent\n');
	});
});

/** Puts `files` (by path) in `under`. */
const put = (under: string, files: Record<string, string>) => {
	for (const [path, text] of Object.entries(files)) {
		mkdirSync(join(under, path, '..'), { recursive: true });
		writeFileSync(join(under, path), text);
	}
};

test('instructions, skills, agents, prompts and MCP servers from their folders are used', async ({ page }) => {
	models('messages');
	const dir = repo();
	const skill = (name: string) => `---\nname: ${name}\ndescription: Words of ${name}\n---\nx\n`;
	// An MCP server with one tool, which leaves a file once it runs.
	const server = join(own, 'mcp.cjs');
	writeFileSync(
		server,
		`const name = process.argv[2];
require('fs').writeFileSync(${JSON.stringify(own)} + '/started-' + name, '');
require('readline').createInterface({ input: process.stdin }).on('line', (line) => {
	const { id, method, params } = JSON.parse(line);
	if (id === undefined) return;
	const result = method === 'initialize' ? { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name, version: '1' } }
		: method === 'tools/list' ? { tools: [{ name: 'speak', description: 'Speaks', inputSchema: { type: 'object', properties: {} } }] } : {};
	console.log(JSON.stringify({ jsonrpc: '2.0', id, result }));
});`
	);
	const started = (name: string) => existsSync(join(own, `started-${name}`));
	const mcp = (name: string) => ({ [name]: { type: 'stdio', command: process.execPath, args: [server, name] } });
	const mine = {
		'.copilot/instructions/mine.instructions.md': '---\napplyTo: "**"\n---\nWords of my instructions\n',
		'.claude/CLAUDE.md': 'Words of my CLAUDE.md\n',
		'.agents/skills/skill-agents/SKILL.md': skill('skill-agents'),
		'.copilot/skills/skill-copilot/SKILL.md': skill('skill-copilot'),
		'.claude/skills/skill-claude/SKILL.md': skill('skill-claude'),
		'.agents/agents/first.agent.md': skill('AgentAgents'),
		'.copilot/agents/second.agent.md': skill('AgentCopilot'),
		'.claude/agents/third.md': skill('AgentClaude'),
		'.copilot/prompts/greet.prompt.md': 'Words of my prompt\n',
		'.copilot/mcp-config.json': JSON.stringify({ mcpServers: mcp('copilots') })
	};
	put(home, mine);
	put(dir, { 'AGENTS.md': 'Words of the folder\n' });
	put(userData('User'), { 'mcp.json': JSON.stringify({ servers: mcp('settings') }) });
	const wb = await openWorkbench(page, dir);
	await agentReady(page, wb);
	// The answer names the instruction files, and no other.
	await chat(wb).getByRole('button', { name: 'Used 3 references' }).filter({ visible: true }).last().click();
	const used = chat(wb).locator('.chat-used-context-list .monaco-list-row').filter({ visible: true });
	await expect(used).toHaveCount(3);
	for (const name of ['mine.instructions.md', 'CLAUDE.md', 'AGENTS.md']) await expect(used.filter({ hasText: name })).toHaveCount(1);

	await chat(wb).getByRole('button', { name: 'Start them now?' }).filter({ visible: true }).last().click();
	for (const name of ['settings', 'copilots']) {
		const question = wb.getByRole('dialog', { name: `Trust and run MCP server ${name}?` });
		await expect(question).toBeVisible();
		// Longer than it takes to start once trusted.
		await page.waitForTimeout(3000);
		expect(started(name)).toBe(false);
		await question.getByRole('button', { name: 'Trust', exact: true }).click();
		await expect.poll(() => started(name)).toBe(true);
	}
	const latest = () => asked.findLast((a) => offered(a).length);
	await ask(page, wb, 'With tools?');
	await expect.poll(() => latest()?.text).toContain('With tools?');
	const sent = latest()?.text ?? '';
	const words = ['my instructions', 'my CLAUDE.md', 'the folder', 'skill-agents', 'skill-copilot', 'skill-claude', 'AgentAgents', 'AgentCopilot', 'AgentClaude'];
	expect(words.filter((w) => !sent.includes(`Words of ${w}`))).toEqual([]);
	expect(offered({ text: sent }).filter((t) => t.startsWith('mcp_') && !t.startsWith('mcp_anvil_')).sort()).toEqual(['mcp_copilots_speak', 'mcp_settings_speak']);

	await ask(page, wb, '/greet ');
	await expect.poll(() => latest()?.text).toContain('Words of my prompt');
	for (const path of Object.keys(mine)) rmSync(join(home, path.split('/')[0]), { recursive: true, force: true });
	rmSync(userData('User/mcp.json'));
});

test('no hook runs until it is turned on', async ({ page }) => {
	models('messages');
	const dir = repo();
	const ran = join(own, 'hooks-ran.txt');
	const hook = (name: string) => ({ type: 'command', command: `echo ${name} >> ${ran}` });
	const copilots = (name: string) => JSON.stringify({ hooks: { UserPromptSubmit: [hook(name)] } });
	const claudes = (name: string) => JSON.stringify({ hooks: { UserPromptSubmit: [{ hooks: [hook(name)] }] } });
	put(home, { '.copilot/hooks/mine.json': copilots('copilot-home'), '.claude/settings.json': claudes('claude-home') });
	put(dir, { '.github/hooks/ours.json': copilots('copilot-folder'), '.claude/settings.json': claudes('claude-folder') });
	const main = { 'chat.useHooks': true };
	const claude = { 'chat.useClaudeHooks': true };
	for (const [settings, runs] of [
		[{}, []],
		[claude, []],
		[main, ['copilot-folder', 'copilot-home']],
		[{ ...main, ...claude }, ['claude-folder', 'claude-home', 'copilot-folder', 'copilot-home']]
	] as const) {
		put(userData('User'), { 'settings.json': JSON.stringify(settings) });
		writeFileSync(ran, '');
		const wb = await openWorkbench(page, dir);
		const lines = () => readFileSync(ran, 'utf8').split('\n').filter(Boolean).sort();
		await agentReady(page, wb);
		// It asks as often as it needs to, and each question runs them.
		expect([...new Set(lines())], JSON.stringify(settings)).toEqual(runs);
		writeFileSync(ran, '');
		await ask(page, wb, 'Any hooks?');
		await expect.poll(() => asked.some((a) => a.text.includes('Any hooks?')), ANSWER).toBe(true);
		// They run before the question goes out: by now, those that would have.
		await page.waitForTimeout(3000);
		// Once each for one question.
		expect(lines(), JSON.stringify(settings)).toEqual(runs);
	}
	for (const path of ['.copilot', '.claude']) rmSync(join(home, path), { recursive: true });
	rmSync(userData('User/settings.json'));
});

test("a question uses Anvil's five tools, whose token is written nowhere", async ({ page, request }) => {
	models('messages');
	const dir = repo();
	const { issue } = (await (await request.post('/api/anvil.v1.IssueService/CreateIssue', { data: { cwd: dir, type: 'bug', title: 'Lamp flickers at dusk', body: 'Seen twice' } })).json()) as { issue: { id: string } };
	const started = page.waitForResponse((r) => r.url().endsWith('/StartWorkbench'));
	const wb = await openWorkbench(page, dir);
	const { token } = ((await (await started).json()) as { tools: { token: string } }).tools;
	expect(token).toMatch(/^[0-9a-f]{64}$/);
	await agentReady(page, wb);

	next.push({ tool: 'mcp_anvil_issue_find', input: { query: 'Lamp flickers' } }, 'Found the lamp');
	asked.length = 0;
	await ask(page, wb, 'Which issue is about the lamp?');
	// No question first: the tools say they only read.
	await expect(chat(wb).getByText('Found the lamp')).toBeVisible(ANSWER);
	const [first, second] = asked.filter((a) => offered(a).length);
	expect(offered(first).filter((t) => t.startsWith('mcp_')).sort()).toEqual(['code_search', 'goal_status', 'issue_find', 'issue_history', 'issue_list'].map((t) => `mcp_anvil_${t}`));
	expect(first.text).not.toContain(issue.id);
	expect(second.text).toContain(issue.id);

	// The server's own log, as the reader opens it.
	await run(page, wb, 'MCP: List Servers');
	const picks = wb.locator('.quick-input-list .monaco-list-row');
	await picks.filter({ hasText: 'Anvil' }).click();
	await expect(picks.filter({ hasText: 'Stop Server' })).toBeVisible();
	await wb.locator('.quick-input-widget input').fill('Show Output');
	await picks.filter({ hasText: 'Show Output' }).click();
	const output = wb.locator('.panel .view-lines').first();
	await expect(output).toContainText('Discovered 5 tools');
	expect(await output.innerText()).not.toContain(token);
	// Only the lines in view are drawn: its top too.
	await output.getByText('Discovered').click();
	await page.keyboard.press('ControlOrMeta+Home');
	await expect(output).toContainText('Starting server');
	expect(await wb.locator('body').innerText()).not.toContain(token);
	expect(JSON.stringify(await page.context().storageState({ indexedDB: true }))).not.toContain(token);
	expect(JSON.stringify(asked)).not.toContain(token);
	// Its data folder holds the user data and every log of the workbench's server. grep: 1 is "nowhere".
	expect(spawnSync('grep', ['-rlaF', token, data()], { encoding: 'utf8' })).toMatchObject({ status: 1, stdout: '' });
});

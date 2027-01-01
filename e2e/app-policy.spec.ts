import { chromium, webkit, type BrowserContext, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { createHash, randomInt } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { join } from 'node:path';
import { expect, test } from './anvil.ts';
import { choose, combobox } from './combobox.ts';
import { typeIn } from './editor.ts';
import { ok, start } from './phone.ts';
import { openWorkbench, repo as workbenchRepo } from './workbench.ts';

// The app window's content policy (crates/desktop/tauri.conf.json), on Anvil's page in a browser: what the reader uses
// shows with no violation, and a script that isn't Anvil's never runs. The window itself (WKWebView on tauri://, its
// IPC) is macOS only: docs/decisions.md, "The app's window has a content policy", has the list to look at there.
const { csp } = (JSON.parse(readFileSync(join(import.meta.dirname, '../crates/desktop/tauri.conf.json'), 'utf8')) as { app: { security: { csp: string } } }).app.security;
const TOKEN = '__TAURI_SCRIPT_NONCE__';
const engines = { chromium, webkit };

/** A server that is not Anvil's: an image, and a script. */
let other: Server;
let elsewhere = '';
test.beforeAll(async () => {
	other = createServer((req, res) => {
		const script = req.url === '/evil.js';
		res.setHeader('content-type', script ? 'text/javascript' : 'image/svg+xml');
		res.end(script ? "window.ran.push('remote')" : '<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"/>');
	});
	await new Promise<void>((resolve) => other.listen(0, '127.0.0.1', resolve));
	elsewhere = `http://127.0.0.1:${(other.address() as AddressInfo).port}`;
});
test.afterAll(() => other.close());

/** Serves Anvil's page with the policy, as Tauri does (`set_csp`): the inline script's hash, and a nonce for the token.
 * The app calls Anvil over IPC; here the page uses HTTP ('self') and WebSockets, which the policy gets on top. */
async function asTheApp(context: BrowserContext, origin: string) {
	await context.route(
		(url) => url.origin === origin && url.pathname !== '/workbench',
		async (route) => {
			if (route.request().resourceType() !== 'document') return route.fallback();
			const response = await route.fetch();
			const nonce = String(randomInt(2 ** 40));
			const body = (await response.text()).replaceAll(TOKEN, nonce);
			const hashes = [...body.matchAll(/<script>([^]*?)<\/script>/g)].map(([, code]) => `'sha256-${createHash('sha256').update(code).digest('base64')}'`);
			expect(hashes, "the page's one inline script").toHaveLength(1);
			const policy = csp
				.replace("script-src 'self'", `script-src 'self' 'nonce-${nonce}' ${hashes.join(' ')}`)
				.replace("connect-src 'self'", `connect-src 'self' ${origin.replace('http', 'ws')}`);
			await route.fulfill({ response, body, headers: { ...response.headers(), 'content-security-policy': policy } });
		}
	);
}

/** Every violation in the page and its frames, in the returned list. A frame that runs no script (a shown diagram) tells
 * only the browser's console; the Workbench's page isn't under the policy. */
async function violations(context: BrowserContext, page: Page): Promise<string[]> {
	const seen: string[] = [];
	await context.exposeBinding('violated', ({ frame }, what: string) => {
		if (!frame.url().includes('/workbench')) seen.push(`${frame.parentFrame() ? 'frame' : 'page'} ${what}`);
	});
	await context.addInitScript(() => {
		addEventListener('securitypolicyviolation', (e) => {
			(window as unknown as { violated: (what: string) => void }).violated(`${e.violatedDirective}: ${e.blockedURI} ${e.sample}`);
		});
	});
	page.on('console', (m) => {
		if (/violates the following|Refused to/.test(m.text()) && !m.location().url.includes('/workbench')) seen.push(m.text());
	});
	return seen;
}

/** A repository with a Local PR of the two files the fake pi's guide names. */
async function repo(page: Page): Promise<string> {
	const dir = workbenchRepo();
	const git = (...args: string[]) => execFileSync('git', args, { cwd: dir });
	const write = (retry: string, fmt: string) => {
		writeFileSync(join(dir, 'src/retry.ts'), retry);
		writeFileSync(join(dir, 'src/fmt.ts'), fmt);
		git('add', '.');
		git('commit', '-qm', 'files');
	};
	mkdirSync(join(dir, 'src'));
	write('export function attempts() {\n\treturn 1;\n}\n', 'export const sum = (a: number, b: number) => a+b;\n');
	git('checkout', '-qb', 'feature');
	write('export function attempts() {\n\treturn 3;\n}\n', 'export const sum = (a: number, b: number) => a + b;\n');
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Retry uploads', body: '' });
	return dir;
}

const DIAGRAMS = ['```mermaid', 'flowchart LR', '  Sync --> Queue', '```', '', '```d2', 'queue -> worker: dispatch', '```'].join('\n');

/** An issue's Mermaid and D2 diagrams, and a guide's picture, each drawn. */
async function drawn(page: Page, dir: string) {
	const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Two diagrams', body: DIAGRAMS });
	await page.goto(`/local/issue?id=${issue.id}`);
	const fence = (lang: string) => page.locator(`[data-testid="fence-diagram"][data-lang="${lang}"]`).first().frameLocator('iframe').locator('svg').first();
	await expect(fence('mermaid')).toContainText('Queue', { timeout: 30_000 });
	await expect(fence('d2')).toContainText('dispatch', { timeout: 30_000 });

	await page.goto(`/local/pr?${new URLSearchParams({ path: dir, n: '1', tab: 'guide' })}`);
	const setup = page.getByRole('form', { name: 'Guide setup' });
	await expect(combobox(page, 'Model')).toBeEnabled();
	await choose(page, 'Model', /^Fast/);
	// Kept from the guide before, on this file's server.
	const pictures = setup.getByLabel('Draw pictures');
	if (!(await pictures.isChecked())) await pictures.locator('xpath=ancestor::label[1]').click();
	await expect(pictures).toBeChecked();
	await setup.getByRole('button', { name: 'Generate' }).click();
	// Its controls wait for the picture's own script.
	await expect(page.getByTestId('illustration').first().getByRole('button', { name: 'Play illustration' })).toBeEnabled({ timeout: 60_000 });
}

test('the policy refuses what nobody listed, and no script by its being inline or evaluated', () => {
	const policy = new Map(csp.split(';').map((d) => d.trim().split(/\s+/)).map(([name, ...sources]) => [name, sources]));
	expect(policy.get('default-src')).toEqual(["'self'"]);
	expect(policy.get('script-src')).toEqual(["'self'", "'wasm-unsafe-eval'"]);
});

for (const [name, engine] of Object.entries(engines)) {
	test.describe(name, () => {
		let context: BrowserContext;
		let page: Page;
		test.beforeEach(async ({ baseURL, storageState }) => {
			const browser = await engine.launch();
			context = await browser.newContext({ baseURL, storageState, viewport: { width: 1400, height: 900 } });
			// Chromium takes a page that `route` answers for one from elsewhere, and keeps it from this machine's addresses:
			// that, not the policy, would then refuse an image or a script.
			if (engine === chromium) await context.grantPermissions(['local-network-access']);
			page = await context.newPage();
		});
		test.afterEach(() => context.browser()?.close());

		test('under the policy, everything the reader uses shows and nothing is refused', async ({ baseURL }) => {
			test.setTimeout(240_000);
			const refused = await violations(context, page);
			await asTheApp(context, baseURL!);
			const dir = await repo(page);
			await page.goto(`/local/pr?${new URLSearchParams({ path: dir, n: '1', tab: 'changes' })}`);
			await expect(page.getByText('return 3;').first()).toBeVisible();

			await drawn(page, dir);

			const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Edited', body: 'Before.' });
			await page.goto(`/local/issue?id=${issue.id}`);
			await page.getByRole('button', { name: 'Edit', exact: true }).click();
			const form = page.getByRole('form', { name: 'Edit issue' });
			await typeIn(page, form, 'Text', 'After.');
			await form.getByRole('button', { name: 'Save' }).click();
			await expect(page.getByText('After.').first()).toBeVisible();
			// An image on the forge's own address, as the server lets through.
			expect(
				await page.evaluate(
					(src) =>
						new Promise((done) => {
							const image = new Image();
							image.onload = () => done('loaded');
							image.onerror = () => done('refused');
							image.src = src;
						}),
					`${elsewhere}/image.svg`
				)
			).toBe('loaded');

			const session = await start(page, dir, { kind: 'shell' });
			await page.goto(`/local/terminal?id=${session}`);
			await page.getByTestId('terminal').click();
			await page.keyboard.type('echo $((40 + 2))-shown');
			await page.keyboard.press('Enter');
			await expect(page.getByTestId('terminal').locator('.xterm-rows')).toContainText('42-shown');

			await openWorkbench(page, dir);
			expect(refused).toEqual([]);
		});

		for (const policy of [true, false]) {
			test(policy ? "under the policy, a script that isn't Anvil's never runs" : 'without the policy the same scripts run', async ({ baseURL }) => {
				const refused = await violations(context, page);
				if (policy) await asTheApp(context, baseURL!);
				await page.goto('/issues');
				await expect(page.getByRole('navigation', { name: 'Anvil' })).toBeVisible();
				await page.evaluate((remote) => {
					Object.assign(window, { ran: [] });
					const add = (tag: 'script' | 'iframe', set: object) => document.body.append(Object.assign(document.createElement(tag), set));
					const says = (what: string) => `<script>parent.ran.push('${what}')</script>`;
					add('script', { textContent: "window.ran.push('inline')" });
					add('script', { src: remote });
					add('iframe', { srcdoc: says('srcdoc') });
					add('iframe', { src: URL.createObjectURL(new Blob([says('blob')], { type: 'text/html' })) });
				}, `${elsewhere}/evil.js`);
				const ran = () => page.evaluate(() => [...(window as unknown as { ran: string[] }).ran].sort());
				if (!policy) return expect.poll(ran).toEqual(['blob', 'inline', 'remote', 'srcdoc']);
				// Long enough for each to have run, as the test without the policy shows.
				await page.waitForTimeout(2000);
				expect(await ran()).toEqual([]);
				// The test above would have seen it, in the page and in a frame.
				expect(refused.filter((r) => r.startsWith('page script-src'))).not.toEqual([]);
				expect(refused.filter((r) => r.startsWith('frame script-src'))).not.toEqual([]);
			});
		}
	});
}

test('in a plain browser page, where nothing replaces the nonce token, the diagrams and the picture draw', async ({ page }) => {
	test.setTimeout(120_000);
	await drawn(page, await repo(page));
	expect(await page.locator('#script-nonce').evaluate((e: HTMLScriptElement) => e.nonce)).toBe(TOKEN);
});

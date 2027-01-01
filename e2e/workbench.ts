// What the workbench specs share: a repository, the workbench opened on it, and extensions installed on its server.
import { expect, webkit, type FrameLocator, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { createServer, request, type IncomingMessage } from 'node:http';
import type { AddressInfo } from 'node:net';
import { crc32, deflateSync } from 'node:zlib';
import { join } from 'node:path';
import { access, cookieFrom } from './anvil.ts';
import { scratch } from './scratch.ts';

export function repo(dir = scratch('workbench-')): string {
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	// The workbench's own commit (VS Code's git extension) reads the repository's config: CI has no global identity.
	git('config', 'user.name', 'T');
	git('config', 'user.email', 't@example.com');
	writeFileSync(join(dir, 'README.md'), '# Hello from the workbench\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	return dir;
}

/** A repository where Anvil makes a goal's worktrees (crates/server/src/local/goals/group.rs, `worktree_path`). */
export function goalWorktree(): string {
	const dir = join(realpathSync(process.env.ANVIL_E2E_DATA ?? ''), 'worktrees', randomUUID(), '1', 'repo');
	mkdirSync(dir, { recursive: true });
	return repo(dir);
}

// The Workbench tab by default here: Changes is the page's own default (the first test).
/** `target` at an address of its own, with `cookie` on every request: on Linux WebKit sends none from a frame on another
 * site, as the app's does. */
async function withCookie(target: string, cookie: string) {
	const ask = (req: IncomingMessage) => request(target + req.url, { method: req.method, headers: { ...req.headers, cookie } });
	const server = createServer((req, res) => {
		const asked = ask(req).on('response', (r) => r.pipe(res.writeHead(r.statusCode ?? 502, r.headers)));
		req.pipe(asked.on('error', () => res.destroy()));
	});
	server.on('upgrade', (req, socket) => {
		const asked = ask(req).on('upgrade', (r, theirs, first) => {
			const headers = r.rawHeaders.map((h, i) => (i % 2 ? `${h}\r\n` : `${h}: `)).join('');
			socket.write(`HTTP/1.1 101 Switching Protocols\r\n${headers}\r\n`);
			socket.write(first);
			theirs.on('error', () => socket.destroy()).pipe(socket.on('error', () => theirs.destroy())).pipe(theirs);
		});
		asked.on('error', () => socket.destroy()).end();
	});
	await new Promise<void>((listening) => server.listen(0, '127.0.0.1', listening));
	return { origin: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, close: () => (server.closeAllConnections(), server.close()) };
}

/** The app's arrangement (docs/decisions.md, "Workbench on loopback HTTP"), in WebKit, the app's engine: its window on
 * another site (`tauri://localhost`; the dev server's address stands in, which may frame a debug build's), the workbench
 * on `dir` framed from 127.0.0.1 (`origin`), its webviews on a second port. */
export async function inWebKit(baseURL: string, dir: string, use: (page: Page, wb: FrameLocator, origin: string) => Promise<void>, init?: () => void) {
	// The pane's cookie, from a real ticket: the frame has no sign-in.
	const traded = cookieFrom(await fetch(`${baseURL}/workbench?ticket=${access('ticket')}`, { redirect: 'manual' }));
	const cookie = `${traded.name}=${traded.value}`;
	const started = await fetch(`${baseURL}/api/anvil.v1.WorkbenchService/StartWorkbench`, {
		method: 'POST',
		headers: { 'content-type': 'application/json', cookie },
		body: JSON.stringify({ folder: dir })
	});
	const start = (await started.json()) as { webviewOrigin: string };
	const [pane, views] = await Promise.all([withCookie(baseURL, cookie), withCookie(start.webviewOrigin, cookie)]);
	const browser = await webkit.launch();
	try {
		const page = await browser.newPage({ viewport: { width: 1400, height: 800 }, storageState: { cookies: [], origins: [] } });
		if (init) await page.addInitScript(init);
		await page.route('**/StartWorkbench', (route) => route.fulfill({ json: { ...start, webviewOrigin: views.origin } }));
		const window = 'http://localhost:5173/';
		await page.route(window, (route) => route.fulfill({ contentType: 'text/html', body: '' }));
		await page.goto(window);
		await page.setContent(`<iframe id="wb" src="${pane.origin}/workbench?path=${encodeURIComponent(dir)}" style="width:1380px;height:780px;border:0"></iframe>`);
		await use(page, page.frameLocator('#wb'), pane.origin);
	} finally {
		await browser.close();
		pane.close();
		views.close();
	}
}

export const review = (dir: string, query = '&tab=workbench') => `/local/review?path=${encodeURIComponent(dir)}${query}`;

/** The workbench on `dir`, started and showing its explorer. */
export async function openWorkbench(page: Page, dir: string) {
	await page.goto(review(dir));
	const pane = page.getByTestId('workbench');
	await expect(pane.getByTestId('workbench-skeleton')).toBeHidden({ timeout: 90_000 });
	const wb = page.frameLocator('iframe[title="Workbench"]');
	await expect(wb.getByRole('treeitem', { name: 'README.md' })).toBeVisible({ timeout: 30_000 });
	return wb;
}

/** Runs a workbench command from its command palette. */
export async function command(page: Page, wb: FrameLocator, name: string) {
	await wb.locator('.monaco-workbench').click({ position: { x: 5, y: 200 } });
	await page.keyboard.press('F1');
	const input = wb.locator('.quick-input-widget input');
	await expect(input).toBeVisible();
	await input.fill(`>${name}`);
	await wb.locator('.quick-input-list .monaco-list-row', { hasText: name }).first().click();
}

/** A zip of `files` (name → bytes), stored uncompressed: a VSIX, without a `zip` command (CI has none). */
export function zip(files: Record<string, Buffer>): Buffer {
	const local: Buffer[] = [];
	const central: Buffer[] = [];
	let offset = 0;
	for (const [name, data] of Object.entries(files)) {
		const header = (sig: number, size: number) => {
			const b = Buffer.alloc(size);
			b.writeUInt32LE(sig, 0);
			return b;
		};
		const fields = (b: Buffer, at: number) => {
			b.writeUInt16LE(20, at); // version needed
			b.writeUInt32LE(crc32(data), at + 10);
			b.writeUInt32LE(data.length, at + 14);
			b.writeUInt32LE(data.length, at + 18);
			b.writeUInt16LE(Buffer.byteLength(name), at + 22);
		};
		const l = header(0x04034b50, 30);
		fields(l, 4);
		const c = header(0x02014b50, 46);
		fields(c, 6);
		c.writeUInt32LE(offset, 42);
		local.push(l, Buffer.from(name), data);
		central.push(c, Buffer.from(name));
		offset += 30 + Buffer.byteLength(name) + data.length;
	}
	const dir = Buffer.concat(central);
	const end = Buffer.alloc(22);
	end.writeUInt32LE(0x06054b50, 0);
	end.writeUInt16LE(Object.keys(files).length, 8);
	end.writeUInt16LE(Object.keys(files).length, 10);
	end.writeUInt32LE(dir.length, 12);
	end.writeUInt32LE(offset, 16);
	return Buffer.concat([...local, dir, end]);
}

/** The workbench server's data, in this file's Anvil data folder (e2e/anvil.ts), set once its server has started. */
const serverData = () => join(process.env.ANVIL_E2E_DATA ?? '', 'workbench');
const pin = JSON.parse(readFileSync(join(import.meta.dirname, '../packages/workbench/server.json'), 'utf8')) as { vscode: { version: string } };
/** The server the e2e Anvil runs (playwright.config.ts), whose command line installs extensions. */
const server = join(import.meta.dirname, '../target/workbench-server', pin.vscode.version, 'bin/code-server-oss');

/** Installs an extension (`files`: its folder's files by name) on the workbench's server, as its own command line does. */
export function installExtension(files: Record<string, string | Buffer>): void {
	const vsix = join(scratch('vsix-'), 'e2e.vsix');
	writeFileSync(vsix, zip(Object.fromEntries(Object.entries(files).map(([name, data]) => [`extension/${name}`, typeof data === 'string' ? Buffer.from(data) : data]))));
	execFileSync(server, ['--server-data-dir', serverData(), '--install-extension', vsix]);
}

export const uninstallExtension = (id: string) => execFileSync(server, ['--server-data-dir', serverData(), '--uninstall-extension', id]);

/** A one-colour 8×8 PNG. */
function png(): Buffer {
	const chunk = (type: string, data: Buffer) => {
		const len = Buffer.alloc(4);
		len.writeUInt32BE(data.length);
		const crc = Buffer.alloc(4);
		crc.writeUInt32BE(crc32(Buffer.concat([Buffer.from(type), data])));
		return Buffer.concat([len, Buffer.from(type), data, crc]);
	};
	const header = Buffer.alloc(13);
	header.writeUInt32BE(8, 0);
	header.writeUInt32BE(8, 4);
	header.set([8, 2, 0, 0, 0], 8);
	const rows = Buffer.concat(Array.from({ length: 8 }, () => Buffer.from([0, ...Array(8).fill([255, 0, 0]).flat()])));
	return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', header), chunk('IDAT', deflateSync(rows)), chunk('IEND', Buffer.alloc(0))]);
}

export const THEME = 'anvil-test.e2e-theme';

/** Installs a theme extension with an icon on the workbench's server, as its own command line does. */
export function installTheme(): void {
	installExtension({
		'package.json': JSON.stringify({
			name: 'e2e-theme',
			publisher: 'anvil-test',
			version: '1.0.0',
			displayName: 'Anvil E2E Theme',
			icon: 'icon.png',
			engines: { vscode: '^1.80.0' },
			categories: ['Themes'],
			contributes: { themes: [{ label: 'Anvil E2E Theme', uiTheme: 'vs-dark', path: './themes/e2e.json' }] }
		}),
		'themes/e2e.json': JSON.stringify({ name: 'Anvil E2E Theme', type: 'dark', colors: { 'editor.background': '#123456' } }),
		'icon.png': png(),
		'README.md': '# About the E2E theme\n\nA theme for the tests.\n'
	});
}

// What the workbench specs share: a repository, the workbench opened on it, and extensions installed on its server.
import { expect, type FrameLocator, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { crc32 } from 'node:zlib';
import { join } from 'node:path';
import { scratch } from './scratch.ts';

export function repo(): string {
	const dir = scratch('workbench-');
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

// The Workbench tab by default here: Changes is the page's own default (the first test).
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

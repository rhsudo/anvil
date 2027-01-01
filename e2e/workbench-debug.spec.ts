import { expect, test } from './anvil.ts';
import type { FrameLocator, Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { goalWorktree, inWebKit, openWorkbench, repo } from './workbench.ts';

// VS Code's debugger in the workbench, with the adapter its server ships (js-debug), on real Node programs.

const MAIN = `const start = 20;
function twice(n) {
	const out = n * 2;
	return out + 2;
}
const answer = twice(start);
console.log('answer', answer);
`;

/** Writes `files` in `dir`, and a launch.json that starts `program` when there is one. */
function program(dir: string, files: Record<string, string>, program?: string): string {
	const launch = { version: '0.2.0', configurations: [{ type: 'node', request: 'launch', name: 'Main', program: `\${workspaceFolder}/${program}` }] };
	for (const [name, text] of Object.entries(program ? { ...files, '.vscode/launch.json': JSON.stringify(launch) } : files)) {
		mkdirSync(dirname(join(dir, name)), { recursive: true });
		writeFileSync(join(dir, name), text);
	}
	return dir;
}

const toolbar = (wb: FrameLocator) => wb.locator('.debug-toolbar');

/** Shows Run and Debug: a click on the tab that is already open would hide the side bar. */
async function runAndDebug(wb: FrameLocator) {
	const tab = wb.getByRole('tab', { name: /^Run and Debug/ });
	if ((await tab.getAttribute('aria-selected', { timeout: 90_000 })) !== 'true') await tab.click();
	await expect(wb.locator('.debug-viewlet, .welcome-view-content').first()).toBeVisible({ timeout: 30_000 });
}

/** Starts launch.json's program with the view's own button. Not from the palette, whose rows move while it filters: js-debug's
 * "Start Debugging and Stop on Entry" can take the click. */
async function start(wb: FrameLocator) {
	await runAndDebug(wb);
	await expect(wb.getByRole('button', { name: 'Debug Launch Configurations: Main' })).toBeVisible({ timeout: 30_000 });
	await wb.locator('.start-debug-action-item .codicon-debug-start').click();
}
const frames = (wb: FrameLocator) => wb.locator('.debug-call-stack .monaco-list-row');
/** The call stack's row for `fn` stopped at `at` (as `main.js:6`). */
const frameAt = (wb: FrameLocator, fn: string, at: string) => frames(wb).filter({ hasText: fn }).filter({ hasText: `${at.replace(':', '')}:` });
/** Waits until the program is stopped in `fn` at `at` (as `main.js:6`) and can be stepped. VS Code announces a stop as it
 * makes it the active one; the call stack shows it earlier, when a step or Continue is still lost. */
async function stoppedIn(wb: FrameLocator, fn: string, at: string) {
	await expect(wb.locator('.monaco-alert', { hasText: 'debugging paused' }).filter({ hasText: new RegExp(`${at}$`) })).toBeAttached({ timeout: 60_000 });
	await expect(frameAt(wb, fn, at)).toBeVisible({ timeout: 30_000 });
}
const variable = (wb: FrameLocator, text: RegExp) => wb.locator('.debug-variables .monaco-list-row', { hasText: text });

async function openFile(wb: FrameLocator, name: string) {
	await wb.getByRole('treeitem', { name, exact: true }).dblclick({ timeout: 60_000 });
	await expect(wb.locator('.editor-instance .view-line').first()).toBeVisible({ timeout: 30_000 });
}

/** Opens `file` and sets a breakpoint on the line with `text`. */
async function breakpoint(page: Page, wb: FrameLocator, file: string, text: string) {
	await openFile(wb, file);
	await wb.locator('.editor-instance .view-line', { hasText: text }).first().click();
	await page.keyboard.press('F9');
	await expect(wb.locator('.editor-instance .codicon-debug-breakpoint')).toBeVisible({ timeout: 30_000 });
}

/** Starts launch.json's program and waits until it is stopped in `fn` at `at`. */
async function startTo(page: Page, wb: FrameLocator, fn: string, at: string) {
	// First: VS Code expands the local variables only in a view that is open when the program stops.
	await start(wb);
	await expect(toolbar(wb)).toBeVisible({ timeout: 60_000 });
	await stoppedIn(wb, fn, at);
}

test('Run and Debug is there and the old notice is gone', async ({ page }) => {
	test.setTimeout(180_000);
	const wb = await openWorkbench(page, program(repo(), { 'main.js': MAIN }, 'main.js'));
	await breakpoint(page, wb, 'main.js', 'return out');
	await start(wb);
	await expect(toolbar(wb)).toBeVisible({ timeout: 60_000 });
	await expect(wb.getByText("Debugging isn't available")).toHaveCount(0);
});

test('a program stops at a breakpoint and shows its variables', async ({ page }) => {
	test.setTimeout(300_000);
	const js = await openWorkbench(page, program(repo(), { 'main.js': MAIN }, 'main.js'));
	await breakpoint(page, js, 'main.js', 'return out');
	await startTo(page, js, 'twice', 'main.js:4');
	await expect(variable(js, /out.*40/)).toBeVisible({ timeout: 30_000 });
	await expect(variable(js, /n.*20/)).toBeVisible();

	// TypeScript as its projects are debugged: compiled with source maps, stopped in the .ts.
	const dir = program(repo(), { 'app.ts': MAIN.replace('(n)', '(n: number): number') }, 'out/app.js');
	execFileSync(process.execPath, [join(import.meta.dirname, '../packages/web/node_modules/typescript/bin/tsc'), '--sourceMap', '--outDir', 'out', '--module', 'commonjs', '--target', 'es2022', 'app.ts'], { cwd: dir });
	const ts = await openWorkbench(page, dir);
	await breakpoint(page, ts, 'app.ts', 'return out');
	await startTo(page, ts, 'twice', 'app.ts:4');
	await expect(variable(ts, /out.*40/)).toBeVisible({ timeout: 30_000 });
});

test('stepping and the debug console work', async ({ page }) => {
	test.setTimeout(240_000);
	const wb = await openWorkbench(page, program(repo(), { 'main.js': MAIN }, 'main.js'));
	await breakpoint(page, wb, 'main.js', 'const answer');
	await startTo(page, wb, '<anonymous>', 'main.js:6');
	await page.keyboard.press('F11'); // Step Into
	await stoppedIn(wb, 'twice', 'main.js:3');
	await page.keyboard.press('F10'); // Step Over
	await stoppedIn(wb, 'twice', 'main.js:4');

	const repl = wb.locator('.repl');
	await repl.locator('.repl-input-wrapper .monaco-editor').click({ timeout: 30_000 });
	await page.keyboard.type('out + 1');
	await page.keyboard.press('Enter');
	await expect(repl.locator('.monaco-list-row', { hasText: /^41$/ })).toBeVisible({ timeout: 30_000 });

	await page.keyboard.press('Shift+F11'); // Step Out
	await stoppedIn(wb, '<anonymous>', 'main.js:7');
	await expect(frames(wb).filter({ hasText: 'twice' })).toHaveCount(0);

	// From line 7 back to the breakpoint, in a new run.
	await page.keyboard.press('Control+Shift+F5'); // Restart
	await stoppedIn(wb, '<anonymous>', 'main.js:6');
	await page.keyboard.press('F5'); // Continue
	await expect(repl).toContainText('answer 42', { timeout: 30_000 });
	await expect(toolbar(wb)).toBeHidden({ timeout: 30_000 });
});

test('an open file is debugged without a launch.json', async ({ page }) => {
	test.setTimeout(180_000);
	const wb = await openWorkbench(page, program(repo(), { 'main.js': MAIN }));
	await breakpoint(page, wb, 'main.js', 'return out');
	await runAndDebug(wb);
	await wb.locator('.welcome-view-content').getByRole('button', { name: /^Run and Debug/ }).click({ timeout: 30_000 });
	await wb.locator('.quick-input-list .monaco-list-row', { hasText: 'Node.js' }).first().click({ timeout: 30_000 });
	await stoppedIn(wb, 'twice', 'main.js:4');
});

test('Stop ends the program', async ({ page }) => {
	test.setTimeout(180_000);
	const dir = program(repo(), { 'main.js': "require('node:fs').writeFileSync(__dirname + '/pid', String(process.pid));\nsetInterval(() => {}, 1000);\n" }, 'main.js');
	const alive = () => {
		try {
			return process.kill(Number(readFileSync(join(dir, 'pid'), 'utf8')), 0);
		} catch {
			return false;
		}
	};
	const wb = await openWorkbench(page, dir);
	await start(wb);
	await expect.poll(alive, { timeout: 60_000 }).toBe(true);
	await page.keyboard.press('Shift+F5'); // Stop
	await expect.poll(alive, { timeout: 30_000 }).toBe(false);
	await expect(toolbar(wb)).toBeHidden();
});

test('breakpoints and watches survive a reload', async ({ page }) => {
	test.setTimeout(240_000);
	const dir = program(repo(), { 'main.js': MAIN }, 'main.js');
	const wb = await openWorkbench(page, dir);
	await breakpoint(page, wb, 'main.js', 'return out');
	await runAndDebug(wb);
	const watches = wb.locator('.debug-watch .monaco-list-row');
	await wb.getByRole('button', { name: /^Watch Section/ }).hover();
	await wb.getByRole('button', { name: 'Add Expression' }).click();
	await page.keyboard.type('n * 100');
	await page.keyboard.press('Enter');
	await expect(watches.filter({ hasText: 'n * 100' })).toBeVisible();

	// VS Code writes its storage 100 ms after a change.
	await page.waitForTimeout(1_000);
	await page.reload();
	await runAndDebug(wb);
	await expect(wb.locator('.debug-breakpoints .monaco-list-row', { hasText: 'main.js' })).toBeVisible({ timeout: 90_000 });
	await expect(watches.filter({ hasText: 'n * 100' })).toBeVisible();
	// Not stoppedIn: VS Code announces the watch's value too, which can replace "debugging paused" at once.
	await start(wb);
	await expect(frameAt(wb, 'twice', 'main.js:4')).toBeVisible({ timeout: 60_000 });
	await expect(watches.filter({ hasText: /n \* 100.*2000/ })).toBeVisible({ timeout: 30_000 });
});

test('an untrusted folder starts no debugging', async ({ page }) => {
	test.setTimeout(240_000);
	const dir = program(goalWorktree(), { 'main.js': "require('node:fs').writeFileSync(__dirname + '/ran', '');\n" }, 'main.js');
	const ran = () => existsSync(join(dir, 'ran'));
	const wb = await openWorkbench(page, dir);
	await openFile(wb, 'main.js');
	const ask = wb.getByRole('dialog').filter({ hasText: 'Debugging executes build tasks and program code from your workspace.' });
	await start(wb);
	await expect(ask).toBeVisible({ timeout: 30_000 });
	// Longer than the program takes to start in a trusted folder.
	await page.waitForTimeout(15_000);
	expect(ran()).toBe(false);
	await ask.getByRole('button', { name: 'Cancel' }).click();
	await page.waitForTimeout(15_000);
	expect(ran()).toBe(false);

	await start(wb);
	await ask.getByRole('button', { name: /Trust/ }).click({ timeout: 30_000 });
	await expect.poll(ran, { timeout: 60_000 }).toBe(true);
});

test('in WebKit: a program stops at a breakpoint', async ({ baseURL }) => {
	test.setTimeout(240_000);
	await inWebKit(baseURL ?? '', program(repo(), { 'main.js': MAIN }, 'main.js'), async (page, wb) => {
		await expect(wb.getByRole('treeitem', { name: 'main.js' })).toBeVisible({ timeout: 120_000 });
		await breakpoint(page, wb, 'main.js', 'return out');
		await runAndDebug(wb);
		// By name, from quick open: in WebKit, VS Code sometimes starts with launch.json read but nothing selected, and Start then
		// asks for a debugger.
		await page.keyboard.press('F1');
		await wb.locator('.quick-input-widget input').fill('debug Main');
		await wb.locator('.quick-input-list .monaco-list-row', { hasText: 'Main' }).click({ timeout: 30_000 });
		await stoppedIn(wb, 'twice', 'main.js:4');
		await expect(variable(wb, /out.*40/)).toBeVisible({ timeout: 30_000 });
	});
});

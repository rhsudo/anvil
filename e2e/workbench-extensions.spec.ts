import { expect, test } from './anvil.ts';
import type { FrameLocator, Page } from '@playwright/test';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { command, installExtension, openWorkbench, repo } from './workbench.ts';

// The parts of VS Code an extension drives in the workbench: tasks, the debugger, the Test Explorer, the refactor preview
// and comment threads, each through a small extension on the workbench's server that calls the API a real one (rust-analyzer) does.

const EXTENSION = `
const vscode = require('vscode');
const fs = require('node:fs');
const sample = { pattern: '**/sample.txt' };

exports.activate = (context) => {
	const on = (...disposables) => context.subscriptions.push(...disposables);

	// As rust-analyzer's "Run Test" lens: a process task of the extension's own type, in the folder.
	on(
		vscode.languages.registerCodeLensProvider(sample, {
			provideCodeLenses: () => [
				new vscode.CodeLens(new vscode.Range(0, 0, 0, 0), { title: 'Run Sample', command: 'e2e.run' }),
				new vscode.CodeLens(new vscode.Range(0, 0, 0, 0), { title: 'Debug Sample', command: 'e2e.debug' })
			]
		}),
		vscode.commands.registerCommand('e2e.run', () => {
			const folder = vscode.workspace.workspaceFolders[0];
			const run = new vscode.ProcessExecution('/bin/sh', ['-c', 'echo "lens ran: $((40 + 2))"'], { cwd: folder.uri.fsPath, env: process.env });
			const task = new vscode.Task({ type: 'e2e', command: 'run' }, folder, 'sample', 'e2e', run, []);
			task.group = vscode.TaskGroup.Build;
			task.presentationOptions = { reveal: vscode.TaskRevealKind.Always, panel: vscode.TaskPanelKind.Dedicated, clear: true };
			return vscode.tasks.executeTask(task);
		})
	);

	// As a debug extension: an adapter for its own type, whose program runs until it is stopped. Each launch it is asked for
	// adds a line to launches.txt.
	const root = vscode.workspace.workspaceFolders[0].uri;
	const debug = (name) => vscode.debug.startDebugging(undefined, { type: 'e2e', name, request: 'launch' });
	on(
		vscode.debug.registerDebugAdapterDescriptorFactory('e2e', {
			createDebugAdapterDescriptor: () => {
				const sent = new vscode.EventEmitter();
				const event = (name) => sent.fire({ type: 'event', seq: 0, event: name });
				return new vscode.DebugAdapterInlineImplementation({
					onDidSendMessage: sent.event,
					handleMessage: ({ seq, command, arguments: args }) => {
						const body = command === 'threads' ? { threads: [{ id: 1, name: 'main' }] } : {};
						sent.fire({ type: 'response', seq: 0, request_seq: seq, success: true, command, body });
						if (command === 'initialize') event('initialized');
						if (command === 'launch') fs.appendFileSync(vscode.Uri.joinPath(root, 'launches.txt').fsPath, args.name + '\\n');
						if (command === 'disconnect') event('terminated');
					},
					dispose: () => sent.dispose()
				});
			}
		}),
		vscode.commands.registerCommand('e2e.debug', () => debug('from the lens')),
		// Settings sync, which Anvil leaves out for good. The call fails; VS Code would say so in a dialog over the page.
		vscode.commands.registerCommand('e2e.sync', () => vscode.commands.executeCommand('workbench.extensions.action.toggleIgnoreExtension', 'anvil-test.e2e-tools').then(undefined, () => {}))
	);

	// One test, on the sample's first line; each run adds a line to runs.txt.
	const tests = vscode.tests.createTestController('e2e', 'E2E');
	const alpha = tests.createTestItem('alpha', 'alpha works', vscode.Uri.joinPath(root, 'sample.txt'));
	alpha.range = new vscode.Range(0, 0, 0, 5);
	tests.items.add(alpha);
	on(
		tests,
		tests.createRunProfile('Run', vscode.TestRunProfileKind.Run, (request) => {
			const run = tests.createTestRun(request);
			run.started(alpha);
			fs.appendFileSync(vscode.Uri.joinPath(root, 'runs.txt').fsPath, 'ran\\n');
			run.passed(alpha, 1);
			run.end();
		}, true),
		tests.createRunProfile('Debug', vscode.TestRunProfileKind.Debug, async (request) => {
			const run = tests.createTestRun(request);
			run.started(alpha);
			await debug('from the test');
			run.passed(alpha, 1);
			run.end();
		}, true)
	);

	// Renames the sample's second line, and the same word in other.txt.
	on(
		vscode.languages.registerRenameProvider(sample, {
			provideRenameEdits: (document, position, name) => {
				const edit = new vscode.WorkspaceEdit();
				edit.replace(document.uri, new vscode.Range(1, 0, 1, 4), name);
				edit.replace(vscode.Uri.joinPath(root, 'other.txt'), new vscode.Range(0, 0, 0, 4), name);
				return edit;
			}
		})
	);

	const comments = vscode.comments.createCommentController('e2e', 'E2E');
	const thread = comments.createCommentThread(vscode.Uri.joinPath(root, 'sample.txt'), new vscode.Range(1, 0, 1, 4), [
		{ body: 'A note on beta', mode: vscode.CommentMode.Preview, author: { name: 'Ada' } }
	]);
	thread.collapsibleState = vscode.CommentThreadCollapsibleState.Expanded;
	on(comments, thread);
};
`;

function install(): void {
	installExtension({
		'package.json': JSON.stringify({
			name: 'e2e-tools',
			publisher: 'anvil-test',
			version: '1.0.0',
			engines: { vscode: '^1.80.0' },
			main: './extension.js',
			activationEvents: ['onStartupFinished'],
			contributes: {
				taskDefinitions: [{ type: 'e2e', properties: { command: { type: 'string' } } }],
				debuggers: [{ type: 'e2e', label: 'E2E' }],
				// Settings sync's own setting, which "Sync This Extension" reads before it asks the missing service to sync.
				configuration: { properties: { 'settingsSync.ignoredExtensions': { type: 'array', default: [] } } },
				commands: [{ command: 'e2e.sync', title: 'E2E: Sync' }]
			}
		}),
		'extension.js': EXTENSION
	});
}

/** A repository with a file the extension works on, and settings that keep the terminal's text in the page. */
function sampleRepo(): string {
	const dir = repo();
	writeFileSync(join(dir, 'sample.txt'), 'alpha\nbeta\n');
	mkdirSync(join(dir, '.vscode'));
	writeFileSync(join(dir, '.vscode/settings.json'), JSON.stringify({ 'terminal.integrated.gpuAcceleration': 'off' }));
	return dir;
}

/** The workbench with the extension, on `dir`, its sample file open and the extension running. */
async function openSample(page: Page, dir: string): Promise<FrameLocator> {
	install();
	const wb = await openWorkbench(page, dir);
	await wb.getByRole('treeitem', { name: 'sample.txt' }).dblclick();
	await expect(wb.locator('.codelens-decoration', { hasText: 'Run Sample' })).toBeVisible({ timeout: 60_000 });
	return wb;
}

test('code lens: Run runs a task, with its output in the terminal, and a tasks.json task runs too', async ({ page }) => {
	test.setTimeout(180_000);
	const dir = sampleRepo();
	writeFileSync(
		join(dir, '.vscode/tasks.json'),
		JSON.stringify({ version: '2.0.0', tasks: [{ label: 'say hello', type: 'shell', command: 'echo "tasks.json ran: $((50 + 5))"', problemMatcher: [] }] })
	);
	const wb = await openSample(page, dir);
	// The first: a sticky command header is a second layer of rows.
	const output = wb.locator('.terminal-wrapper.active .xterm-rows').first();

	await wb.locator('.codelens-decoration a', { hasText: 'Run Sample' }).click();
	await expect(output).toContainText('lens ran: 42', { timeout: 30_000 });

	await command(page, wb, 'Tasks: Run Task');
	await wb.locator('.quick-input-list .monaco-list-row', { hasText: 'say hello' }).first().click({ timeout: 30_000 });
	await expect(output).toContainText('tasks.json ran: 55', { timeout: 30_000 });
});

test('Test Explorer: a test is listed, and runs from the view and from the button beside it', async ({ page }) => {
	test.setTimeout(180_000);
	const dir = sampleRepo();
	const runs = () => (existsSync(join(dir, 'runs.txt')) ? readFileSync(join(dir, 'runs.txt'), 'utf8').split('\n').length - 1 : 0);
	const wb = await openSample(page, dir);

	await wb.getByRole('tab', { name: /^Testing/ }).click({ timeout: 30_000 });
	const row = wb.locator('.test-explorer .monaco-list-row', { hasText: 'alpha works' });
	await expect(row).toBeVisible({ timeout: 30_000 });
	await expect(row.locator('.codicon-testing-passed-icon')).toHaveCount(0);
	await row.hover();
	await row.getByRole('button', { name: /^Run Test/ }).click();
	await expect.poll(runs, { timeout: 30_000 }).toBe(1);
	await expect(row.locator('.codicon-testing-passed-icon')).toBeVisible();

	await wb.locator('.editor-instance .testing-run-glyph').first().click();
	await expect.poll(runs, { timeout: 30_000 }).toBe(2);
});

test('refactor preview: a rename over two files is shown first, and changes both only when applied', async ({ page }) => {
	test.setTimeout(180_000);
	const dir = sampleRepo();
	const read = (name: string) => readFileSync(join(dir, name), 'utf8');
	writeFileSync(join(dir, 'other.txt'), 'beta too\n');
	const wb = await openSample(page, dir);

	await wb.locator('.editor-instance .view-line', { hasText: 'beta' }).click();
	await page.keyboard.press('F2');
	const name = wb.locator('.rename-box input.rename-input');
	await expect(name).toBeVisible({ timeout: 30_000 });
	await name.fill('gamma');
	await page.keyboard.press('ControlOrMeta+Enter');

	const preview = wb.locator('.bulk-edit-panel');
	await expect(preview.locator('.monaco-list-row', { hasText: 'sample.txt' })).toBeVisible({ timeout: 30_000 });
	await expect(preview.locator('.monaco-list-row', { hasText: 'other.txt' })).toBeVisible();
	expect([read('sample.txt'), read('other.txt')]).toEqual(['alpha\nbeta\n', 'beta too\n']);

	await preview.getByRole('button', { name: 'Apply' }).click();
	await expect.poll(() => [read('sample.txt'), read('other.txt')], { timeout: 30_000 }).toEqual(['alpha\ngamma\n', 'gamma too\n']);
});

test('comment thread: an extension’s thread shows in the editor and in the Comments panel', async ({ page }) => {
	test.setTimeout(180_000);
	const wb = await openSample(page, sampleRepo());
	await expect(wb.locator('.review-widget', { hasText: 'A note on beta' })).toBeVisible({ timeout: 30_000 });
	await command(page, wb, 'Comments: Focus on Comments View');
	await expect(wb.locator('.comments-panel .monaco-list-row', { hasText: 'A note on beta' })).toBeVisible({ timeout: 30_000 });
});

test('debug: a Debug lens and a debugged test start the debugger', async ({ page }) => {
	test.setTimeout(180_000);
	const dir = sampleRepo();
	const launches = () => (existsSync(join(dir, 'launches.txt')) ? readFileSync(join(dir, 'launches.txt'), 'utf8') : '');
	const wb = await openSample(page, dir);
	const running = wb.locator('.debug-toolbar');
	expect(launches()).toBe('');

	await wb.locator('.codelens-decoration a', { hasText: 'Debug Sample' }).click();
	await expect(running).toBeVisible({ timeout: 30_000 });
	await expect.poll(launches, { timeout: 30_000 }).toBe('from the lens\n');
	await page.keyboard.press('Shift+F5'); // Stop
	await expect(running).toBeHidden({ timeout: 30_000 });

	await wb.getByRole('tab', { name: /^Testing/ }).click();
	const row = wb.locator('.test-explorer .monaco-list-row', { hasText: 'alpha works' });
	await row.hover({ timeout: 30_000 });
	await row.getByRole('button', { name: /^Debug Test/ }).click();
	await expect(running).toBeVisible({ timeout: 30_000 });
	await expect.poll(launches, { timeout: 30_000 }).toBe('from the lens\nfrom the test\n');
});

test("missing service: a call to a part of VS Code that isn't here is named in the window log", async ({ page }) => {
	test.setTimeout(180_000);
	const wb = await openSample(page, sampleRepo());
	await command(page, wb, 'E2E: Sync');
	await command(page, wb, 'Developer: Show Window Log');
	// VS Code's own stack trace follows and scrolls the line away: the panel's filter brings it back.
	await wb.getByPlaceholder(/^Filter \(e\.g\. text/).fill('The workbench has no');
	await expect(wb.locator('.output-view .view-lines')).toContainText('The workbench has no UserDataAutoSyncService.triggerSync', { timeout: 30_000 });
});

import { expect, test } from './anvil.ts';
import { choose, combobox } from './combobox.ts';
import type { Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';

// The console beside every page: the repository's session starts from New session, which follows the page's repository;
// the console's tabs don't (the session stays, on the same socket, across pages). It resumes, offers Add repository for
// a PR whose repository isn't added, and keeps its open state and width.

const fake = `node ${JSON.stringify(join(import.meta.dirname, '../tests/fake-cli/fake-cli.mjs'))}`;
const FORGE = 'https://forge.example';
const api = (page: Page, method: string, data: object) => page.request.post(`/api/anvil.v1.${method}`, { data });

/** A repository on the forge, or, without `origin`, one Anvil can start a goal in: a start fetches origin, and FORGE isn't there. */
function repo(prefix: string, origin = true): string {
	const dir = scratch(prefix);
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	git('commit', '-q', '--allow-empty', '-m', 'base');
	if (origin) git('remote', 'add', 'origin', `${FORGE}/rh/${basename(dir)}.git`);
	return dir;
}

async function settings(page: Page, command: string, base: string) {
	await page.goto('/?section=terminals');
	await page.getByLabel('Claude Code command').fill(command);
	await page.getByLabel('pi command').fill(command);
	await page.getByRole('link', { name: 'Forgejo', exact: true }).click();
	await page.getByLabel('Forgejo base URL').fill(base);
	await page.getByRole('button', { name: 'Save', exact: true }).first().click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' }).first()).toBeVisible();
}

const panel = (page: Page) => page.getByTestId('repo-side-panel');
const newSession = (page: Page) => panel(page).getByRole('button', { name: 'New session' });
/** The dock's repository picker: it names the repository the dock is about. */
const repoPick = (page: Page) => panel(page).getByRole('combobox', { name: 'Repository' });
const screen = (page: Page) => panel(page).getByTestId('terminal').locator('.xterm-rows');

test('the repository session starts from the page, stays across pages, resumes, adds a repository and keeps its place', async ({ page }) => {
	await page.goto('/?section=forgejo');
	const before = await page.getByLabel('Forgejo base URL').inputValue();
	await settings(page, fake, FORGE);
	const a = repo('panel-a-', false);
	const b = repo('panel-b-');
	const c = repo('panel-c-');
	const sessions: string[] = [];
	try {
		for (const path of [a, b]) expect((await api(page, 'LocalService/AddRepo', { path })).ok()).toBe(true);
		const issue = await (await api(page, 'IssueService/CreateIssue', { cwd: a, type: 'work', title: 'Panel issue', body: 'b' })).json();
		const started = await api(page, 'GoalService/StartSetup', { issueId: issue.issue.id, kind: 'claude' });
		expect(started.ok(), await started.text()).toBe(true);
		const setup = await started.json();
		sessions.push(setup.sessionId);

		// Closed until the reader opens it; then it's the review's repository, with no session yet.
		await page.goto(`/local/review?path=${encodeURIComponent(a)}`);
		await expect(panel(page)).toBeHidden();
		await page.getByRole('button', { name: 'Open the console' }).click();
		// The goal's setup session already runs, in a tab: New session is where the repository's own starts.
		await newSession(page).click();
		await expect(repoPick(page)).toContainText(basename(a));
		const sockets: string[] = [];
		page.on('websocket', (ws) => void (ws.url().includes('/terminal/') && sockets.push(ws.url())));
		await panel(page).getByRole('button', { name: 'Start with Claude Code' }).click();
		await expect(screen(page)).toContainText(/claude-repo-settings\.json.*ready/);
		const expand = await panel(page).getByRole('link', { name: 'Session page' }).getAttribute('href');
		sessions.push(new URL(expand ?? '', 'http://x').searchParams.get('id') ?? '');

		// Issues (no repository: the last one stays) → the goal → its issue: the same session, the same socket.
		await page.getByRole('link', { name: 'Issues', exact: true }).click();
		await page.getByRole('link', { name: /Panel issue/ }).first().click();
		await expect(page).toHaveURL(/\/local\/goal\?id=/);
		await page.getByRole('link', { name: /Issue: Panel issue/ }).click();
		await expect(page).toHaveURL(/\/local\/issue\?id=/);
		await expect(screen(page)).toContainText('ready');
		expect(sockets).toHaveLength(1);

		// Collapsed and its width: both kept across a reload.
		await page.evaluate(() => localStorage.setItem('anvil.repoPanel.width', '520'));
		await panel(page).getByRole('button', { name: 'Collapse Console' }).click();
		await page.reload();
		await expect(panel(page)).toBeHidden();
		await page.getByRole('button', { name: 'Open the console' }).click();
		await expect.poll(async () => Math.round((await panel(page).boundingBox())?.width ?? 0)).toBe(520);

		// A PR from another added repository: the console keeps its tab; New session is about that repository. One not
		// added offers Add repository.
		await page.goto(`/pr/rh/${basename(b)}/1`);
		await expect(screen(page)).toContainText('ready');
		await newSession(page).click();
		await expect(repoPick(page)).toContainText(basename(b));
		await expect(panel(page).getByRole('button', { name: 'Start with Claude Code' })).toBeVisible();
		await page.goto('/pr/rh/nowhere/1');
		await newSession(page).click();
		await expect(panel(page)).toContainText("rh/nowhere isn't added on this machine.");
		await panel(page).getByLabel('Repository folder').fill(c);
		await panel(page).getByRole('button', { name: 'Add repository' }).click();
		await expect(repoPick(page)).toContainText(basename(c));

		// Cancel ends the idle session (its tab goes); Resume reopens its conversation in the same row.
		await page.goto(`/local/review?path=${encodeURIComponent(a)}`);
		await panel(page).getByRole('tab', { name: /^Repository/ }).click();
		await panel(page).getByRole('button', { name: 'Cancel' }).click();
		await expect(panel(page).getByRole('tab', { name: /^Repository/ })).toHaveCount(0);
		await newSession(page).click();
		await expect(panel(page).getByRole('region', { name: 'Repository session' })).toContainText(/Claude Code\s*ended/);
		await panel(page).getByRole('button', { name: 'Resume', exact: true }).click();
		await expect(screen(page)).toContainText(/--resume\|[^|]+\|?ready/);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		for (const path of [a, b, c]) await api(page, 'LocalService/RemoveRepo', { path });
		await settings(page, '', before);
	}
});

test('the repository session with pi runs the picked model', async ({ page }) => {
	await page.goto('/?section=forgejo');
	const before = await page.getByLabel('Forgejo base URL').inputValue();
	await settings(page, fake, FORGE);
	const a = repo('panel-model-');
	let id = '';
	try {
		expect((await api(page, 'LocalService/AddRepo', { path: a })).ok()).toBe(true);
		await page.goto(`/local/review?path=${encodeURIComponent(a)}`);
		const open = page.getByRole('button', { name: 'Open the console' });
		await expect(panel(page).filter({ visible: true }).or(open)).toBeVisible();
		if (await open.isVisible()) await open.click();
		const rows = panel(page).getByRole('region', { name: 'Repository session' }).getByRole('listitem');
		await expect(rows.filter({ hasText: 'Claude Code' }).getByRole('button', { name: 'Start with Claude Code' })).toBeVisible();
		await expect(rows.filter({ hasText: 'Claude Code' }).getByRole('combobox')).toHaveCount(0);
		await expect(combobox(page, "pi session's model")).toHaveText("pi's default");
		await choose(page, "pi session's model", 'local/fast');
		await panel(page).getByRole('button', { name: 'Start with pi' }).click();
		await expect(screen(page)).toContainText(/--model\|local\/fast\|.*anvil-repo\.ts.*ready/);
		id = new URL((await panel(page).getByRole('link', { name: 'Session page' }).getAttribute('href')) ?? '', 'http://x').searchParams.get('id') ?? '';
	} finally {
		if (id) {
			await api(page, 'TerminalService/CancelSession', { id });
			await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		}
		await api(page, 'LocalService/RemoveRepo', { path: a });
		await settings(page, '', before);
	}
});

test('a repository session per CLI: Start with pi beside Claude Code, and the picker switches the panel between them', async ({ page }) => {
	await page.goto('/?section=forgejo');
	const before = await page.getByLabel('Forgejo base URL').inputValue();
	await settings(page, fake, FORGE);
	const a = repo('panel-cli-');
	const sessions: string[] = [];
	const shownId = async () => new URL((await panel(page).getByRole('link', { name: 'Session page' }).getAttribute('href')) ?? '', 'http://x').searchParams.get('id') ?? '';
	try {
		expect((await api(page, 'LocalService/AddRepo', { path: a })).ok()).toBe(true);
		await page.goto(`/local/review?path=${encodeURIComponent(a)}`);
		const open = page.getByRole('button', { name: 'Open the console' });
		await expect(panel(page).filter({ visible: true }).or(open)).toBeVisible();
		if (await open.isVisible()) await open.click();
		await panel(page).getByRole('button', { name: 'Start with Claude Code' }).click();
		await expect(screen(page)).toContainText(/claude-repo-settings\.json.*ready/);
		const claude = await shownId();
		sessions.push(claude);
		// One CLI's session open: New session shows it, and the other CLI can start beside it.
		await newSession(page).click();
		await expect(panel(page).getByRole('button', { name: 'Start with Claude Code' })).toHaveCount(0);
		await expect(panel(page).getByRole('button', { name: 'Show the Claude Code session' })).toBeVisible();
		await panel(page).getByRole('button', { name: 'Start with pi' }).click();
		await expect(screen(page)).toContainText(/anvil-repo\.ts.*ready/);
		const pi = await shownId();
		sessions.push(pi);
		expect(pi).not.toBe(claude);

		// Both: a tab each, the one just started shown; the other's tab switches to it, and each keeps its own controls.
		const tabs = panel(page).getByRole('tablist', { name: 'Running sessions' }).getByRole('tab');
		await expect(tabs).toHaveCount(2);
		await expect(tabs.nth(1)).toHaveAttribute('aria-selected', 'true');
		await tabs.nth(0).click();
		await expect(screen(page)).toContainText(/claude-repo-settings\.json.*ready/);
		expect(await shownId()).toBe(claude);
		await expect(panel(page).getByRole('button', { name: 'Pause' })).toBeVisible();
		await expect(panel(page).getByRole('checkbox', { name: 'PR updates' })).toBeVisible();
		// Cancel ends only the shown one (its tab goes); the other runs on, and New session offers Resume for the ended one.
		await panel(page).getByRole('button', { name: 'Cancel' }).click();
		await expect(tabs).toHaveCount(1);
		await expect(screen(page)).toContainText(/anvil-repo\.ts.*ready/);
		expect(await shownId()).toBe(pi);
		await newSession(page).click();
		await expect(panel(page).getByRole('region', { name: 'Repository session' })).toContainText(/Claude Code\s*ended/);
		await expect(panel(page).getByRole('button', { name: 'Resume', exact: true })).toBeVisible();
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: a });
		await settings(page, '', before);
	}
});

import { expect, test, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';

// Goal setup (goals/group-sessions PR 2): a saved issue's page sets up a goal; the fake CLI proposes an interview, the
// facts and a plan through Anvil's /mcp as a real one would; each waits beside the terminal for the reader. Close
// stores the goal, which then has its page and is listed on Goals and in Local.

const fake = `node ${join(import.meta.dirname, '../tests/fake-cli/fake-cli.mjs')}`;

const PLAN = `# Plan: faster reviews

Virtualise the diff.

## Group 1: Virtual list

Facts: 1

- [ ] Render only the visible rows — verify: \`true\`

## Group 2: Progress

Facts: 2

- [ ] Show a progress bar — verify: manual
`;

function repo(): string {
	const dir = scratch('goal-');
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	writeFileSync(join(dir, 'a.txt'), 'a\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	writeFileSync(join(dir, 'plan.md'), PLAN);
	return dir;
}

async function setCommands(page: Page, command: string) {
	await page.goto('/');
	await page.getByLabel('Claude Code command').fill(command);
	await page.getByLabel('pi command').fill(command);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
}

const screen = (page: Page) => page.getByTestId('terminal').locator('.xterm-rows');

async function say(page: Page, text: string) {
	await page.getByTestId('terminal').click();
	await page.keyboard.type(text);
	await page.keyboard.press('Enter');
}

const api = (page: Page, method: string, data: object) => page.request.post(`/api/anvil.v1.${method}`, { data });
const sessionId = (page: Page) => new URL(page.url()).searchParams.get('id')!;

test('a saved issue is set up as a goal: interview, facts and plan beside the terminal, then Close stores it', async ({ page }) => {
	test.setTimeout(120_000);
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	await setCommands(page, fake);
	const dir = repo();
	const sessions: string[] = [];
	try {
		await page.goto('/local');
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add' }).click();
		await expect(page.getByTestId('worktree').filter({ hasText: 'main' })).toBeVisible();

		// An issue, approved and saved.
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: `New issue in ${basename(dir)}` }).click();
		await page.getByTestId('editor').locator('.monaco-editor').click();
		await page.keyboard.type('Reviews of big PRs are slow');
		await page.getByRole('button', { name: 'Start with Claude Code' }).click();
		await expect(page).toHaveURL(/\/local\/terminal\?id=/);
		sessions.push(sessionId(page));
		await expect(screen(page)).toContainText('ready');
		await say(page, 'propose Speed up reviews');
		await page.getByRole('region', { name: 'Proposed issue' }).getByRole('button', { name: 'Approve', exact: true }).click();
		const approved = page.getByRole('complementary', { name: 'Approved issue' });
		await approved.getByRole('button', { name: 'Save' }).click();
		await expect(approved.getByTestId('issue-progress')).toHaveText('Saved in Anvil, not filed.');
		await approved.getByRole('link', { name: 'Open the issue' }).click();

		// Set up goal: a setup session with the issue as its prompt.
		await page.getByRole('button', { name: 'Set up goal with Claude Code' }).click();
		await expect(page).toHaveURL(/\/local\/terminal\?id=/);
		sessions.push(sessionId(page));
		await expect(screen(page)).toContainText('Use the goal-setup skill');
		await expect(screen(page)).toContainText('ready');

		// The interview: the recommended answer is preselected; the answers and the note reach the agent.
		await say(page, 'interview');
		const interview = page.getByRole('region', { name: 'Interview' });
		await expect(interview.getByRole('radio', { name: /Big ones only/ })).toBeChecked();
		await interview.getByLabel('Note').fill('Only on the Changes tab');
		await interview.getByRole('button', { name: 'Send answers' }).click();
		await expect(screen(page)).toContainText('answer: answered');
		await expect(screen(page)).toContainText('Note: Only on the Changes tab');

		// The facts: a comment sends them back; accepted, with an edit, they go to the agent.
		await say(page, 'facts');
		const facts = page.getByRole('region', { name: 'Facts' });
		await expect(facts.getByTestId('fact')).toHaveCount(2);
		await facts.getByLabel('Comment on fact 2').fill('Say where it shows');
		await facts.getByRole('button', { name: 'Send for revision' }).click();
		await expect(screen(page)).toContainText('answer: revise');
		await say(page, 'facts');
		await expect(facts.getByLabel('Comment on fact 2')).toHaveValue('');
		await facts.getByTestId('fact').nth(1).getByRole('button', { name: 'Edit' }).click();
		await facts.getByLabel('Fact 2', { exact: true }).fill('A progress bar shows above the diff while it loads.');
		for (const box of await facts.getByRole('checkbox', { name: 'Accept' }).all()) await box.check();
		await facts.getByRole('button', { name: 'Accept facts' }).click();
		await expect(screen(page)).toContainText('answer: accepted');
		await expect(screen(page)).toContainText('A progress bar shows above the diff');

		// The plan: annotated as an issue is, with the groups Anvil parsed beside it.
		await say(page, 'plan plan.md');
		const plan = page.getByRole('region', { name: 'Proposed plan' });
		await expect(plan.getByRole('region', { name: 'Parsed groups' })).toContainText('2 groups');
		await expect(plan.getByRole('region', { name: 'Parsed groups' })).toContainText('1.1 Render only the visible rows');
		await expect(page.getByRole('button', { name: 'Close', exact: true })).toBeHidden();
		await plan.getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(screen(page)).toContainText('answer: approved');

		// Close stores the goal.
		await page.getByRole('button', { name: 'Close', exact: true }).click();
		await expect(page.getByRole('status').filter({ hasText: /^Closed/ })).toBeVisible();
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await expect(page.getByRole('heading', { name: 'Speed up reviews', level: 1 })).toBeVisible();
		await expect(page.getByTestId('goal-state')).toHaveText('ready');
		await expect(page.getByTestId('group')).toHaveCount(2);
		await expect(page.getByTestId('group').first()).toContainText('Render only the visible rows');
		await expect(page.getByTestId('stage')).toHaveCount(5); // interview, facts ×2, plan, groups

		// A correction stays with its wording.
		await page.getByLabel('Correction', { exact: true }).fill('Use a spinner instead.');
		await page.getByLabel(/wording it replaces/).fill('Show a progress bar');
		await page.getByRole('button', { name: 'Add correction' }).click();
		await expect(page.getByTestId('correction')).toContainText('Use a spinner instead. (replaces “Show a progress bar”)');

		// Listed on Goals and under its repository in Local.
		await page.getByRole('link', { name: 'Goals', exact: true }).first().click();
		await expect(page.getByTestId('goal').filter({ hasText: 'Speed up reviews' })).toContainText('ready');
		await page.goto('/local');
		await expect(page.getByRole('list', { name: `Goals in ${basename(dir)}` }).getByTestId('goal')).toHaveCount(1);
		expect(errors).toEqual([]);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		await page.goto('/local');
		await expect(page.getByTestId('terminal-session').filter({ hasText: 'running since' })).toHaveCount(0);
		// Cancel returns before the CLI has exited; Dismiss is refused until it has.
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

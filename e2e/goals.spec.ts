import { toSessionPage } from './dock.ts';
import { editor, typeIn } from './editor.ts';
import { expect, test, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';

// Goal setup (goals/group-sessions PR 2): a saved issue's page sets up a goal; the fake CLI proposes an interview, the
// facts and a plan through Anvil's /mcp as a real one would; each waits beside the terminal for the reader. Close
// stores the goal, which then has its page and is listed on Goals and in Local.
//
// Group sessions (PR 3a): the goal page starts group 1 in its own worktree; the fake CLI completes its steps through
// /mcp (a verify fails, then passes), the reader ticks the manual one beside the terminal, Close checks the commits,
// and Group done unlocks group 2.
//
// PR 3b: with origin on Forgejo, Close pushes the branch and opens the PR; once it merges, the goal page shows the
// group done and group 2 can start.

// Quoted: the server splits the command like a shell, and the checkout's path may hold a space.
const fake = `node ${JSON.stringify(join(import.meta.dirname, '../tests/fake-cli/fake-cli.mjs'))}`;

const PLAN = `# Plan: faster reviews

Virtualise the diff.

## Group 1: Virtual list

Facts: 1

- [ ] Render only the visible rows — verify: \`true\`

## Group 2: Progress

Facts: 2

- [ ] Show a progress bar — verify: evidence
`;

function repo(plan = PLAN): string {
	const dir = scratch('goal-');
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	writeFileSync(join(dir, 'a.txt'), 'a\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	// The group's commits are checked against the repository's identity.
	git('config', 'user.email', 't@example.com');
	git('config', 'user.name', 'T');
	writeFileSync(join(dir, 'plan.md'), plan);
	return dir;
}

async function setCommands(page: Page, command: string) {
	await page.goto('/?section=terminals');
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
		await page.getByRole('button', { name: '+ Repository' }).click();
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		await expect(page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('worktree')).toBeVisible();

		// An issue, approved and saved.
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: `New issue in ${basename(dir)}` }).click();
		await page.getByTestId('editor').locator('.monaco-editor').click();
		await page.keyboard.type('Reviews of big PRs are slow');
		await page.getByRole('button', { name: 'Start with Claude Code' }).click();
		await toSessionPage(page);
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
		await toSessionPage(page);
		sessions.push(sessionId(page));
		await expect(screen(page)).toContainText('Use the goal-setup skill');
		await expect(screen(page)).toContainText('ready');

		// The interview: Use fills in the recommended answer; the answers and the note reach the agent.
		await say(page, 'interview');
		const interview = page.getByRole('region', { name: 'Interview' });
		await interview.getByRole('button', { name: 'Use', exact: true }).first().click();
		await expect(interview.getByRole('radio', { name: /Big ones only/ })).toBeChecked();
		await interview.getByRole('button', { name: '+ Note' }).click();
		await typeIn(page, interview, 'Note', 'Only on the Changes tab');
		await interview.getByRole('button', { name: 'Save', exact: true }).click();
		// A fourth question shows the agent's reason for asking it.
		await interview.getByRole('button', { name: 'Which teams?' }).click();
		await expect(interview.getByTestId('reason')).toHaveText('Why ask: Only the reader knows who reviews big diffs.');
		await interview.getByRole('button', { name: 'Send answers' }).click();
		await expect(screen(page)).toContainText('answer: answered');
		await expect(screen(page)).toContainText('Note: Only on the Changes tab');

		// The facts: a comment sends them back; accepted, with an edit, they go to the agent.
		await say(page, 'facts');
		const facts = page.getByRole('region', { name: 'Facts' });
		await expect(facts.getByTestId('fact')).toHaveCount(2);
		await facts.getByRole('button', { name: 'Comment on fact 2' }).click();
		await typeIn(page, facts, 'Comment', 'Say where it shows');
		await facts.getByRole('button', { name: 'Save', exact: true }).click();
		await expect(facts.getByTestId('fact').nth(1)).toContainText('Say where it shows');
		// The comment button opens its editor again, after a save.
		await facts.getByRole('button', { name: 'Comment on fact 2' }).click();
		await expect(editor(facts, 'Comment')).toBeVisible();
		await facts.getByRole('button', { name: 'Cancel', exact: true }).click();
		await facts.getByRole('button', { name: 'Send for revision' }).click();
		await expect(screen(page)).toContainText('answer: revise');
		await say(page, 'facts');
		await expect(facts.getByText('Say where it shows')).toHaveCount(0);
		await facts.getByRole('button', { name: 'Edit fact 2' }).click();
		await typeIn(page, facts, 'Fact 2', 'A progress bar shows above the diff while it loads.');
		await facts.getByRole('button', { name: 'Save', exact: true }).click();
		await facts.getByRole('button', { name: 'Accept all' }).click();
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
		await page.getByRole('button', { name: '+ Correction' }).click();
		await typeIn(page, page, 'Correction', 'Use a spinner instead.');
		await typeIn(page, page, "The plan's wording it replaces", 'Show a progress bar');
		await page.getByRole('button', { name: 'Add correction' }).click();
		await expect(page.getByTestId('correction')).toContainText('Use a spinner instead. (replaces “Show a progress bar”)');

		// On the Goals board, in its repository's lane.
		await page.getByRole('link', { name: 'Goals', exact: true }).first().click();
		await expect(page.locator(`[id="${dir}"]`).getByTestId('board-card').filter({ hasText: 'Speed up reviews' })).toHaveCount(1);
		expect(errors).toEqual([]);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		// Cancel returns before the CLI has exited; Dismiss is refused until it has.
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

const GROUPS = `# Plan: one file

## Group 1: The file

Facts: 1

- [ ] Make made.txt — verify: \`test -f made.txt\`
- [ ] Look at it — verify: evidence

## Group 2: Progress

Facts: 2

- [ ] Show a progress bar — verify: evidence
`;

/** A saved issue set up as a goal (facts accepted, plan approved, Close): the goal page. */
const VERDICTS = 'Each finding: Not a bug, the sample review names files this change never touched.';

// The end of a group: finish_group runs no test here. It pushes to the goal's PR when origin is on Forgejo, then waits
// for CI there and the review, whose findings come from the fake pi. The verdicts are recorded, and the next
// finish_group waits for CI only, then closes the group itself: Close never shows.
async function finishThroughAnvil(page: Page) {
	await expect(page.getByRole('button', { name: 'Close', exact: true })).toBeHidden();
	await say(page, 'finish Adds made.txt.');
	// The findings, then what to do (the answer's end: its start has scrolled off).
	await expect(screen(page)).toContainText('a.txt loses its first value.');
	await expect(screen(page)).toContainText('there is no second review');
	await expect(page.getByRole('button', { name: 'Close', exact: true })).toBeHidden();
	await say(page, 'finish Adds made.txt.');
	await expect(screen(page)).toContainText('Record your verdicts first');
	await say(page, `verdicts ${VERDICTS}`);
	await expect(screen(page)).toContainText('answer: recorded.');
	await say(page, 'finish Adds made.txt.');
	await expect(screen(page)).toContainText('answer: finished');
	await expect(screen(page)).toContainText('group 1 is closed');
	await expect(page.getByRole('button', { name: 'Close', exact: true })).toBeHidden();
}

async function setUpGoal(page: Page, dir: string, sessions: string[]) {
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	await expect(page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('worktree')).toBeVisible();
	await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: `New issue in ${basename(dir)}` }).click();
	await page.getByTestId('editor').locator('.monaco-editor').click();
	await page.keyboard.type('One file is missing');
	await page.getByRole('button', { name: 'Start with Claude Code' }).click();
	await toSessionPage(page);
	sessions.push(sessionId(page));
	await expect(screen(page)).toContainText('ready');
	await say(page, 'propose Add the file');
	await page.getByRole('region', { name: 'Proposed issue' }).getByRole('button', { name: 'Approve', exact: true }).click();
	const approved = page.getByRole('complementary', { name: 'Approved issue' });
	await approved.getByRole('button', { name: 'Save' }).click();
	await expect(approved.getByTestId('issue-progress')).toHaveText('Saved in Anvil, not filed.');
	await approved.getByRole('link', { name: 'Open the issue' }).click();
	await page.getByRole('button', { name: 'Set up goal with Claude Code' }).click();
	await toSessionPage(page);
	sessions.push(sessionId(page));
	await expect(screen(page)).toContainText('ready');
	await say(page, 'facts');
	const facts = page.getByRole('region', { name: 'Facts' });
	await expect(facts.getByTestId('fact')).toHaveCount(2);
	await facts.getByRole('button', { name: 'Accept all' }).click();
	await facts.getByRole('button', { name: 'Accept facts' }).click();
	await expect(screen(page)).toContainText('answer: accepted');
	await say(page, 'plan plan.md');
	await page.getByRole('region', { name: 'Proposed plan' }).getByRole('button', { name: 'Approve', exact: true }).click();
	await expect(screen(page)).toContainText('answer: approved');
	await page.getByRole('button', { name: 'Close', exact: true }).click();
	await page.getByRole('link', { name: 'Open the goal' }).click();
	await expect(page.getByTestId('goal-state')).toHaveText('ready');
}

test('a group runs in its own worktree: steps through /mcp, a manual tick, and its finish goes on to group 2 in the same session', async ({ page }) => {
	test.setTimeout(150_000);
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	await setCommands(page, fake);
	const dir = repo(GROUPS);
	const sessions: string[] = [];
	try {
		await setUpGoal(page, dir, sessions);
		const groups = page.getByTestId('group');
		// Why a group can't start yet shows in its body, under the header's actions.
		await expect(groups.nth(1)).toContainText("Starts in the goal's session when group 1 closes");

		// Start group: a group session working at once (the goal's plan is approved: no plan mode), its steps beside
		// the terminal.
		await page.getByRole('button', { name: 'Start goal with Claude Code' }).click();
		await toSessionPage(page);
		sessions.push(sessionId(page));
		await expect(screen(page)).toContainText('Use the group-session skill');
		await expect(screen(page)).not.toContainText('--permission-mode');
		await expect(screen(page)).toContainText('Use the group-session skill');
		const steps = page.getByRole('complementary', { name: 'Steps' });
		await expect(steps.getByTestId('step')).toHaveCount(2);

		// A session may still plan in plan mode: leaving it puts the plan beside the terminal; a denial goes back with
		// the feedback, an approval lets the session out of plan mode.
		await say(page, 'exitplan Make the file first.');
		const draft = page.getByRole('region', { name: 'Proposed draft' });
		await expect(draft.getByTestId('proposal-title')).toHaveText('Draft: group 1');
		await draft.getByRole('button', { name: '+ Overall comment' }).click();
		await typeIn(page, draft, 'Overall comment', 'Say which file.');
		await draft.getByRole('button', { name: 'Save', exact: true }).click();
		await draft.getByRole('button', { name: 'Deny with feedback' }).click();
		await expect(screen(page)).toContainText('plan: deny');
		await expect(screen(page)).toContainText('Say which file.');
		await say(page, 'exitplan Make made.txt, then look at it.');
		await draft.getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(screen(page)).toContainText('plan: allow');
		await expect(draft).toBeHidden();

		// A verify that fails returns its output; the work makes it pass.
		await say(page, 'step 1.1');
		await expect(screen(page)).toContainText('answer: failed');
		// Ticking past a verify says what it does before it asks for the reason.
		await steps.getByRole('button', { name: 'Tick with a reason…' }).click();
		await expect(steps).toContainText('Mark this step done without its verify');
		await expect(steps).toContainText('your reason goes in the pull request');
		await steps.getByRole('button', { name: 'Cancel' }).click();
		await say(page, 'make made.txt');
		await say(page, 'commit Add made.txt');
		await expect(screen(page)).toContainText('committed');
		await say(page, 'step 1.1');
		await expect(screen(page)).toContainText('answer: passed');
		await expect(steps.getByLabel('done')).toHaveCount(1);

		// A manual step the session can't check: it asks, saying what to check, and its ask waits in the inbox (counted
		// on its link), where the reader ticks it with what they checked. Then the agent finishes, which closes the
		// group: no Close click.
		await expect(page.getByRole('button', { name: 'Close', exact: true })).toBeHidden();
		const here = page.url();
		await say(page, 'tool complete_step {"id":"1.2","ask":"Open made.txt and read it."}');
		await expect(screen(page)).toContainText("reader's inbox");
		const inboxLink = page.getByRole('link', { name: /^Inbox/ });
		await expect(inboxLink).toContainText(/\d/);
		await inboxLink.click();
		await page.getByTestId('inbox-step').filter({ hasText: 'Look at it' }).click();
		const card = page.getByRole('region', { name: 'Manual step' });
		await expect(card).toContainText('group 1: The file');
		await expect(card.getByTestId('inbox-message')).toContainText('Open made.txt and read it.');
		await card.getByLabel('What you checked').fill('made.txt is there');
		await card.getByRole('button', { name: 'Tick', exact: true }).click();
		await expect(page.getByTestId('step-ticked')).toBeVisible();
		await expect(page.getByTestId('inbox-step').filter({ hasText: 'Look at it' })).toHaveCount(0);
		await page.goto(here);
		await expect(steps.getByLabel('done')).toHaveCount(2);
		// A step with no command is checked with evidence, not by hand.
		await expect(steps.getByTestId('step').nth(1)).toContainText('— evidence');
		await say(page, 'deviation The file holds one word');
		await expect(screen(page)).toContainText('answer: recorded.');
		await finishThroughAnvil(page);
		// The goal is the session: group 2 starts here at once.
		await expect(screen(page)).toContainText('Group 2 has started');
		// The session's steps are group 2's now, none of group 1's done ones.
		await expect(steps.getByLabel('done')).toHaveCount(0);
		await expect(steps.getByTestId('step')).toHaveCount(1);
		await expect(steps.getByTestId('step').first()).toContainText('Show a progress bar');

		// Group done on group 1: nothing merged; group 2 goes on.
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await expect(groups.first()).toContainText('closed');
		await expect(groups.first()).toContainText('Deviation: The file holds one word');
		await expect(groups.first()).toContainText('Notes: Adds made.txt.');
		await groups.first().getByTestId('approved-draft').getByText('Approved plan').click();
		await expect(groups.first().getByTestId('approved-draft')).toContainText('Make made.txt, then look at it.');
		await groups.first().getByRole('button', { name: 'Group done' }).click();
		await expect(groups.first()).toContainText('done');
		await expect(groups.nth(1)).toContainText('running');
		await expect(groups.nth(1).getByRole('button', { name: 'Open session' })).toBeVisible();
		expect(errors).toEqual([]);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

test('One-shot from the issue page: a goal of one group, started in plan mode in its terminal', async ({ page }) => {
	test.setTimeout(120_000);
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	await setCommands(page, fake);
	const dir = repo();
	const sessions: string[] = [];
	try {
		await page.goto('/local');
		await page.getByRole('button', { name: '+ Repository' }).click();
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		await expect(page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('worktree')).toBeVisible();
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: `New issue in ${basename(dir)}` }).click();
		await page.getByTestId('editor').locator('.monaco-editor').click();
		await page.keyboard.type('The readme is missing');
		await page.getByRole('button', { name: 'Start with Claude Code' }).click();
		await toSessionPage(page);
		sessions.push(sessionId(page));
		await expect(screen(page)).toContainText('ready');
		await say(page, 'propose Write the readme');
		await page.getByRole('region', { name: 'Proposed issue' }).getByRole('button', { name: 'Approve', exact: true }).click();
		const approved = page.getByRole('complementary', { name: 'Approved issue' });
		await approved.getByRole('button', { name: 'Save' }).click();
		await expect(approved.getByTestId('issue-progress')).toHaveText('Saved in Anvil, not filed.');
		await approved.getByRole('link', { name: 'Open the issue' }).click();
		await expect(page).toHaveURL(/\/local\/issue\?id=/);
		const issueUrl = page.url();

		// The split button: its right part picks One-shot; Open PR at start shows only then.
		await expect(page.getByRole('menuitem', { name: /Open PR at start/ })).toHaveCount(0);
		await page.getByRole('button', { name: 'More choices' }).click();
		await expect(page.getByRole('menuitem', { name: /Open PR at start/ })).toHaveCount(0);
		await page.getByRole('menuitem', { name: /One-shot/ }).click();
		await page.getByRole('button', { name: 'More choices' }).click();
		await expect(page.getByRole('menuitem', { name: /Open PR at start/ })).toBeVisible();
		await page.keyboard.press('Escape');
		await page.getByRole('button', { name: 'One-shot with Claude Code' }).click();

		// The group's session, in plan mode.
		await toSessionPage(page);
		sessions.push(sessionId(page));
		await expect(screen(page)).toContainText('--permission-mode|plan');
		await expect(screen(page)).toContainText('Use the group-session skill');
		// No steps until its plan is approved: no empty Steps panel beside the terminal.
		await expect(page.getByRole('complementary', { name: 'Steps' })).toHaveCount(0);

		// Listed on Goals, and on the issue page, which hides the split button while it is in progress.
		await page.getByRole('link', { name: 'Goals', exact: true }).first().click();
		await expect(page.getByTestId('board-card').filter({ hasText: 'Write the readme' })).toBeVisible();
		await page.goto(issueUrl);
		await expect(page.getByRole('link', { name: 'Goal: Write the readme' })).toBeVisible();
		await expect(page.getByRole('button', { name: 'More choices' })).toHaveCount(0);
		expect(errors).toEqual([]);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

// A stand-in Forgejo that takes PRs; `merged` flips PR 1.
const TOKEN = 'e2e-goals-token-7c2d';
let forgejo: Server;
let forge = '';
let merged = false;
// Group 1's PR has one finished CI run, its `test` job failed (the watcher's history).
let ciFailed = false;
const job = { id: 90, run_id: 9, name: 'test', status: 'failure', attempt: 1, steps: [] };
const pulls: Record<string, unknown>[] = [];

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const path = req.url?.split('?')[0] ?? '';
		const json = (body: unknown, status = 200) => {
			res.statusCode = status;
			res.setHeader('content-type', 'application/json');
			if (Array.isArray(body)) res.setHeader('x-total-count', String(body.length));
			res.end(JSON.stringify(body));
		};
		const pr = () => {
			const repository = { full_name: 'rh/anvil', name: 'anvil', owner: { login: 'rh' }, archived: false };
			const asked = pulls[0] ?? {};
			return {
				number: 1, html_url: `${forge}/rh/anvil/pulls/1`, title: asked.title, body: asked.body, user: { login: 'me' },
				state: merged ? 'closed' : 'open', merged, draft: false, mergeable: true,
				created_at: '2026-12-05T09:00:00Z', updated_at: '2026-12-05T09:00:00Z', labels: [], requested_reviewers: [], assignees: [],
				comments: 0, review_comments: 0, additions: 1, deletions: 0, changed_files: 1,
				base: { ref: asked.base, sha: 'base-sha', repo: repository }, head: { ref: asked.head, sha: 'head-sha', repo: repository }
			};
		};
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (req.headers.authorization !== `token ${TOKEN}`) return json({ message: 'user does not exist' }, 401);
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') return json([]);
		if (req.method === 'POST' && path === '/api/v1/repos/rh/anvil/pulls') {
			let raw = '';
			req.on('data', (c) => (raw += c));
			req.on('end', () => {
				pulls.push(JSON.parse(raw));
				json(pr(), 201);
			});
			return;
		}
		// Close edits the goal's PR, opened when group 1 started: Forgejo answers 201.
		if (req.method === 'PATCH' && path === '/api/v1/repos/rh/anvil/pulls/1') {
			let raw = '';
			req.on('data', (c) => (raw += c));
			req.on('end', () => {
				// An edit names only what it changes; the rest is null.
				Object.assign(pulls[0], Object.fromEntries(Object.entries(JSON.parse(raw)).filter(([, v]) => v !== null)));
				json(pr(), 201);
			});
			return;
		}
		if (path === '/api/v1/repos/rh/anvil/pulls/1') return json(pr());
		if (path === '/api/v1/repos/rh/anvil/statuses/head-sha') return json([]);
		// CI is green at every commit finish_group pushes.
		if (path.startsWith('/api/v1/repos/rh/anvil/statuses/')) {
			const sha = path.split('/').at(-1);
			return json([{ id: 1, context: 'checks', status: 'success', state: 'success', sha, target_url: '', description: '', created_at: '2026-12-12T00:00:00Z', updated_at: '2026-12-12T00:00:00Z' }]);
		}
		if (path === '/api/v1/repos/rh/anvil/actions/runs') {
			const runs = ciFailed ? [{ id: 9, index_in_repo: 9, workflow_id: 'pr.yml', event: 'pull_request', title: 'Change', commit_sha: 'head-sha' }] : [];
			return json({ total_count: runs.length, workflow_runs: runs });
		}
		if (path === '/api/v1/repos/rh/anvil/actions/runs/9/jobs') return json([job]);
		if (path === '/api/v1/repos/rh/anvil/actions/jobs/90') return json(job);
		json({ message: 'not found' }, 404);
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	forge = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});

test.afterAll(() => forgejo.close());

test('with origin on Forgejo, one PR and one session run both groups, each with its plan; its CI joins the history; its merge finishes group 1', async ({ page }) => {
	test.setTimeout(240_000);
	await setCommands(page, fake);
	await page.goto('/?section=connection');
	await page.getByLabel('Forgejo base URL').fill(forge);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
	const dir = repo(GROUPS);
	// origin names the Forgejo repository; fetches and pushes go to a bare repository.
	const bare = scratch('origin-');
	const git = (cwd: string, ...args: string[]) => execFileSync('git', args, { cwd }).toString().trim();
	git(bare, 'init', '-q', '--bare', '-b', 'main');
	const url = `${forge}/rh/anvil.git`;
	git(dir, 'remote', 'add', 'origin', url);
	git(dir, 'config', `url.${bare}.insteadOf`, url);
	git(dir, 'push', '-q', '-u', 'origin', 'main');
	git(dir, 'remote', 'set-head', 'origin', 'main');
	const sessions: string[] = [];
	try {
		await setUpGoal(page, dir, sessions);
		const groups = page.getByTestId('group');
		await page.getByRole('button', { name: 'Start goal with Claude Code' }).click();
		await toSessionPage(page);
		sessions.push(sessionId(page));
		await expect(screen(page)).toContainText('ready');
		await say(page, 'exitplan Make made.txt.');
		await page.getByRole('region', { name: 'Proposed draft' }).getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(screen(page)).toContainText('plan: allow');
		await say(page, 'make made.txt');
		await say(page, 'commit Add made.txt');
		await expect(screen(page)).toContainText('committed');
		await say(page, 'step 1.1');
		await expect(screen(page)).toContainText('answer: passed');
		const steps = page.getByRole('complementary', { name: 'Steps' });
		await steps.getByRole('checkbox', { name: /1\.2 Look at it/ }).check();
		await finishThroughAnvil(page);
		await expect(screen(page)).toContainText('CI is green at the head');
		// The goal is the session: group 2 starts here at once, and records its plan (no approval).
		await expect(screen(page)).toContainText('Group 2 has started');
		await say(page, 'tool record_plan {"plan":"Write b.txt beside made.txt."}');
		await expect(screen(page)).toContainText('answer: recorded');

		// One PR for the goal, opened when group 1 started (`WIP:` while group 2 runs); its close wrote group 1's checkpoint in.
		expect(pulls).toHaveLength(1);
		expect(String(pulls[0].title)).toBe('WIP: Add the file');
		const branch = String(pulls[0].head);
		expect(pulls[0].base).toBe('main');
		const body = String(pulls[0].body);
		expect(body).toContain('Adds made.txt.');
		expect(body).toContain('## Checkpoints');
		expect(body).toContain('### Group 1: The file');
		expect(body).toContain('## Verdicts');
		expect(body).toContain(VERDICTS);
		expect(git(bare, 'rev-parse', branch)).toBe(git(dir, 'rev-parse', branch));
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await expect(groups.first()).toContainText('closed');
		await expect(groups.first().getByRole('link', { name: 'PR' })).toHaveAttribute('href', `${forge}/rh/anvil/pulls/1`);
		// A checkpoint's header: its number, then its group as a tag.
		const review = page.getByTestId('stage').filter({ hasText: /checkpoint 1\s*group 1/ });
		await review.locator('summary').click();
		await expect(review).toContainText(VERDICTS);
		await expect(groups.first()).toContainText("Its commits are on the goal's PR");
		// Closed on an open PR: its merge makes it done, so there is nothing to click; group 2 still runs.
		await expect(groups.first().getByRole('button', { name: 'Group done' })).toHaveCount(0);
		await expect(page.getByTestId('goal-ready')).toHaveCount(0);
		// Group 2: the same PR and the same session, and each group's plan on the page.
		await expect(groups.nth(1)).toContainText('running');
		await expect(groups.nth(1).getByRole('link', { name: 'PR' })).toHaveAttribute('href', `${forge}/rh/anvil/pulls/1`);
		const got = await (await api(page, 'GoalService/GetGoal', { id: sessionId(page) })).json();
		expect(got.groups.map((g: { sessionId: string }) => g.sessionId)).toEqual([sessions.at(-1), sessions.at(-1)]);
		await expect(groups.first().getByTestId('approved-draft')).toContainText('Approved plan');
		await groups.nth(1).getByTestId('approved-draft').getByText('Group plan').click();
		await expect(groups.nth(1).getByTestId('approved-draft')).toContainText('Write b.txt beside made.txt.');

		// Its CI finished: the watcher (every minute) records it, and the goal page lists it under the group.
		await expect(groups.first().getByTestId('group-history')).toHaveCount(0);
		ciFailed = true;
		await expect(async () => {
			await page.reload();
			await expect(groups.first().getByTestId('group-history')).toContainText('CI failed on #1: test', { timeout: 1000 });
		}).toPass({ timeout: 90_000 });

		// Group 2's work lands elsewhere (Group done): every group is in, so the goal's PR is ready for review, and the
		// closed group on it has nothing to click.
		await groups.nth(1).getByRole('button', { name: 'Group done' }).click();
		await expect(groups.nth(1)).toContainText('done');
		await expect(page.getByTestId('goal-ready')).toContainText('All groups complete: PR #1 is ready for your review.');
		await expect(page.getByTestId('goal-ready').getByRole('link', { name: 'PR #1' })).toHaveAttribute('href', `${forge}/rh/anvil/pulls/1`);
		await expect(groups.first()).not.toContainText('The next group starts');
		await expect(groups.first().getByRole('button', { name: 'Group done' })).toHaveCount(0);

		// Merged: the next read shows group 1 done, and nothing waits on the PR.
		merged = true;
		await page.reload();
		await expect(groups.first()).toContainText('done');
		await expect(page.getByTestId('goal-ready')).toHaveCount(0);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await api(page, 'AuthService/ClearToken', {});
		await setCommands(page, '');
	}
});

test('a repository session\'s PR updates (history typed into it) can be turned off and stay off', async ({ page }) => {
	await setCommands(page, fake);
	const dir = repo();
	const started = await api(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd: dir, purpose: 'repo' });
	expect(started.ok()).toBe(true);
	const id = (await started.json()).session.id as string;
	try {
		await page.goto(`/local/terminal?id=${encodeURIComponent(id)}`);
		const toggle = page.getByRole('checkbox', { name: 'PR updates' });
		await expect(toggle).toBeChecked();
		await toggle.uncheck();
		await expect(toggle).not.toBeChecked();
		await page.reload();
		await expect(page.getByRole('checkbox', { name: 'PR updates' })).not.toBeChecked();
	} finally {
		await api(page, 'TerminalService/CancelSession', { id });
		await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

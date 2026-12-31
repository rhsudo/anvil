// What the goal specs share (goals.spec.ts, terminals.spec.ts): a scratch repository with a plan, the fake CLI as both
// agents, typing to it, and a saved issue set up as a goal through the UI.
import { toSessionPage } from './dock.ts';
import { expect, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';

export const fake = `node ${JSON.stringify(join(import.meta.dirname, '../tests/fake-cli/fake-cli.mjs'))}`;

export const PLAN = `# Plan: faster reviews

Virtualise the diff.

## Group 1: Virtual list

Facts: 1
Leaves main working: unused. Nothing reads it yet.

- [ ] Render only the visible rows — verify: \`true\`

## Group 2: Progress

Facts: 2
Leaves main working: complete. It is the last part.

- [ ] Show a progress bar — verify: evidence
`;

export function repo(plan = PLAN): string {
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
	// Committed: the goal's work session reads it in the goal's worktree, a checkout of main.
	writeFileSync(join(dir, 'plan.md'), plan);
	git('add', 'plan.md');
	git('commit', '-qm', 'plan');
	return dir;
}

export async function setCommands(page: Page, command: string) {
	await page.goto('/?section=terminals');
	await page.getByLabel('Claude Code command').fill(command);
	await page.getByLabel('pi command').fill(command);
	await settingsSaved(page);
}

/** Settings save as they change: leaves the field being typed in, then waits for every save to end. Nothing is said when
 * nothing changed (the value was already stored); a refusal fails. */
export async function settingsSaved(page: Page) {
	await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
	await expect(page.getByTestId('saves')).toHaveText(/^(Saved)?$/);
}

export const screen = (page: Page) => page.getByTestId('terminal').locator('.xterm-rows');

export async function say(page: Page, text: string) {
	// What is typed before the terminal has connected is lost. A page just loaded draws a new one, empty until then.
	await expect(screen(page)).toHaveText(/\S/);
	await page.getByTestId('terminal').click();
	await page.keyboard.type(text);
	await page.keyboard.press('Enter');
}

export const api = (page: Page, method: string, data: object) => page.request.post(`/api/anvil.v1.${method}`, { data });
export const sessionId = (page: Page) => new URL(page.url()).searchParams.get('id')!;

/** What `act` sends to decide a goal's card, to send again later as a repeated or late request would: it must be refused. */
export async function decision(page: Page, act: () => Promise<void>) {
	const [sent] = await Promise.all([page.waitForRequest('**/anvil.v1.GoalService/DecideGoalProposal'), act()]);
	return async () => {
		const r = await page.request.post(sent.url(), { headers: { 'content-type': sent.headers()['content-type'] }, data: sent.postDataBuffer()! });
		expect(r.ok()).toBe(false);
		expect(await r.text()).toContain('The card has changed');
	};
}

/** The fake CLI's facts' tests, in order. */
export const FACT_TESTS = ['e2e/diff.spec.ts › a 2,000 line diff scrolls smoothly', 'checked by hand'];

export const VERDICTS = 'Each finding: Not a bug, the sample review names files this change never touched.';

// The end of a group: finish_group finds no scripts/test-changed.sh here, so it runs no test, then waits for the review,
// whose findings come from the fake pi. The verdicts are recorded, and the next finish_group closes the group itself,
// pushing to the goal's PR when origin is on Forgejo: Close never shows.
export async function finishThroughAnvil(page: Page) {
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

/** A saved issue's goal in setup, its facts accepted: its work session's page, the plan next. */
export async function acceptedFacts(page: Page, dir: string, sessions: string[]) {
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	await expect(page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('worktree')).toBeVisible();
	await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: `New issue in ${basename(dir)}` }).click();
	// A bug never gets a goal; a Work issue's own session would read `Work: …`, as the goal's work session does.
	await page.getByRole('group', { name: 'Type' }).getByRole('button', { name: 'Idea' }).click();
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
	await expect(approved.getByTestId('issue-progress')).toHaveText('Saved in Anvil.');
	await approved.getByRole('link', { name: 'Open the issue' }).click();
	await page.getByRole('button', { name: 'Set up goal with Claude Code' }).click();
	await toSessionPage(page);
	sessions.push(sessionId(page));
	await expect(screen(page)).toContainText('ready');
	await say(page, 'facts');
	const facts = page.getByRole('region', { name: 'Facts' });
	await expect(facts.getByTestId('fact')).toHaveCount(2);
	// Each fact names the test that proves it, or says it is checked by hand.
	await expect(facts.getByTestId('fact-test')).toHaveText(FACT_TESTS);
	await facts.getByRole('button', { name: 'Accept all' }).click();
	await facts.getByRole('button', { name: 'Accept facts' }).click();
	await expect(screen(page)).toContainText('answer: accepted');
}

/** A saved issue set up as a goal (facts accepted, plan approved with one pull request for the goal): the goal page. */
export async function setUpGoal(page: Page, dir: string, sessions: string[]) {
	await acceptedFacts(page, dir, sessions);
	await say(page, 'plan plan.md');
	const card = page.getByRole('region', { name: 'Proposed plan' });
	const approve = card.getByRole('button', { name: 'Approve', exact: true });
	await expect(approve).toBeVisible();
	// A one-group plan has no choice.
	const whole = card.getByRole('button', { name: 'One for the goal' });
	if (await whole.isVisible()) await whole.click();
	await approve.click();
	// Approved, the goal is ready; its work session stays, waiting for group 1's plan.
	await expect(screen(page)).toContainText('the goal is ready');
	await page.getByRole('link', { name: 'Open the goal' }).click();
	await expect(page.getByTestId('goal-state')).toHaveText('not started');
}

/** Start goal on the goal page: group 1 starts in the goal's work session (setUpGoal's, the last of `sessions`), typed
 * into it. Its page, and its id. */
export async function startGoal(page: Page, sessions: string[]): Promise<string> {
	const goal = new URL(page.url()).searchParams.get('id')!;
	const id = sessions.at(-1)!;
	await page.getByRole('button', { name: 'Start goal with Claude Code' }).click();
	await expect.poll(async () => (await (await api(page, 'GoalService/GetGoal', { id: goal })).json()).groups[0].sessionId).toBe(id);
	// The start opens the console on it: folded, as toSessionPage leaves it, so the page's terminal is the only one.
	const dock = page.getByTestId('repo-side-panel');
	await expect(dock.getByRole('link', { name: 'Session page' })).toHaveAttribute('href', new RegExp(`id=${id}`));
	await dock.getByRole('button', { name: 'Collapse Console' }).click();
	await page.goto(`/local/terminal?id=${encodeURIComponent(id)}`);
	await expect(screen(page)).toContainText(/you said: \[Anvil\] Group 1 of \S+ started/);
	return id;
}

/** Group `n`'s plan in Anvil's template, as the work session writes it: each accepted fact proved by every step. */
export function groupPlan(n: number, facts: string[], steps: string[]): string {
	const ids = steps.map((_, i) => `${n}.${i + 1}`).join(', ');
	const proved = facts.map((f) => `- Fact ${f}: as accepted — proved by: ${ids}\n`).join('');
	return (
		`## Context\n\nThe repository as it is.\n\n## Facts\n\n${proved}- The brief names the work — source: brief.md:1\n\n` +
		`## Steps\n\n${steps.join('\n')}\n\n## Risks\n\nNone.\n`
	);
}

/** The goal of the session page open: its Open the goal link's. */
export async function goalOf(page: Page): Promise<string> {
	const href = (await page.getByRole('link', { name: 'Open the goal' }).getAttribute('href'))!;
	return new URL(href, 'http://x').searchParams.get('id')!;
}

/** In the goal's work session on group `n`: propose a plan that departs from the goal plan's (the helper's facts say
 * "as accepted", so it always does), approve it beside the terminal, and build it in the same session (its id). */
export async function buildApprovedPlan(page: Page, n: number, facts: string[], steps: string[]): Promise<string> {
	await expect(screen(page)).toContainText(new RegExp(`Use the group-session skill|Group ${n} (of \\S+ started|has started)`));
	await say(page, `tool propose_steps ${JSON.stringify({ markdown: groupPlan(n, facts, steps) })}`);
	const draft = page.getByRole('region', { name: 'Proposed draft' });
	await expect(draft.getByTestId('proposal-title')).toHaveText(`Draft: group ${n}`);
	await draft.getByRole('button', { name: 'Approve', exact: true }).click();
	await expect(draft).toBeHidden();
	await expect(screen(page)).toContainText('answer: approved');
	return sessionId(page);
}

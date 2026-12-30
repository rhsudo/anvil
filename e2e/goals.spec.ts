import { toSessionPage } from './dock.ts';
import { editor, typeIn } from './editor.ts';
import { expect, test } from './anvil.ts';
import { choose, combobox } from './combobox.ts';
import type { Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { createServer, type Server } from 'node:http';
import { mkdirSync, writeFileSync } from 'node:fs';
import type { AddressInfo } from 'node:net';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';
import { acceptedFacts, api, buildApprovedPlan, decision, fake, FACT_TESTS, finishThroughAnvil, goalOf, groupPlan, repo, say, screen, sessionId, setCommands, setUpGoal, startGoal, VERDICTS, settingsSaved } from './goal.ts';

/** Group k (0 first) picked on the goal page's Progress tab: its detail, the only group shown. */
async function pickGroup(page: Page, k: number) {
	await page.getByTestId('group-row').nth(k).click();
	return page.getByTestId('group');
}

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
		await page.getByRole('group', { name: 'Type' }).getByRole('button', { name: 'Work' }).click();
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
		await expect(approved.getByTestId('issue-progress')).toHaveText('Saved in Anvil.');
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
		const again = await decision(page, () => facts.getByRole('button', { name: 'Send for revision' }).click());
		await expect(screen(page)).toContainText('answer: revise');
		await say(page, 'facts');
		await expect(facts.getByTestId('fact')).toHaveCount(2);
		await expect(facts.getByText('Say where it shows')).toHaveCount(0);
		// The first card's answer, sent again, leaves the revised card waiting: it is edited and accepted below.
		await again();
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

		// Approved, the goal is stored and its work session stays for group 1's plan: no Close.
		await expect(screen(page)).toContainText('the goal is ready');
		await expect(page.getByRole('button', { name: 'Close', exact: true })).toBeHidden();
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await expect(page.getByRole('heading', { name: 'Speed up reviews', level: 1 })).toBeVisible();
		await expect(page.getByTestId('goal-state')).toHaveText('not started');
		await expect(page.getByTestId('group-row')).toHaveCount(2);
		await expect(page.getByTestId('group')).toContainText('Render only the visible rows');
		// Decisions holds the record a kind at a time: interview, facts ×2, plan, groups.
		await page.getByRole('tab', { name: /^Decisions/ }).click();
		for (const kind of ['Interview 1', 'Facts 2', 'Plan 1', 'Groups 1']) await expect(page.getByRole('button', { name: kind, exact: true })).toBeVisible();

		// A correction stays with its wording.
		await page.getByRole('button', { name: 'Corrections 0', exact: true }).click();
		await page.getByRole('button', { name: '+ Correction' }).click();
		await typeIn(page, page, 'Correction', 'Use a spinner instead.');
		await typeIn(page, page, "The plan's wording it replaces", 'Show a progress bar');
		await page.getByRole('button', { name: 'Add correction' }).click();
		await expect(page.getByTestId('correction')).toContainText('Use a spinner instead. (replaces “Show a progress bar”)');
		// Accepted, it words its fact for the review sessions.
		await page.getByTestId('correction').getByRole('button', { name: 'Accept' }).click();
		await expect(page.getByTestId('correction')).toContainText('Accepted: review sessions check this wording.');
		await expect(page.getByTestId('correction').getByRole('button', { name: 'Accept' })).toHaveCount(0);

		// On the Issues board, in its repository's lane.
		await page.getByRole('link', { name: 'Issues', exact: true }).first().click();
		await expect(page.locator(`[id="${dir}"]`).getByTestId('board-card').filter({ hasText: 'Speed up reviews' })).toHaveCount(1);
		// Listed on Goals under Active, found by search; its row opens it.
		await page.getByRole('link', { name: 'Goals', exact: true }).first().click();
		await expect(page.getByRole('tab', { name: /^Active/ })).toHaveAttribute('aria-selected', 'true');
		await page.getByLabel('Search goals').fill('speed up');
		await expect(page.getByTestId('goal-row')).toHaveCount(1);
		await page.getByTestId('goal-row').filter({ hasText: 'Speed up reviews' }).click();
		await expect(page.getByRole('heading', { name: 'Speed up reviews', level: 1 })).toBeVisible();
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
Leaves main working: unused. Nothing reads it yet.

- [ ] Make made.txt — verify: \`test -f made.txt\`
- [ ] Look at it — verify: evidence

## Group 2: Progress

Facts: 2
Leaves main working: complete. It is the last part.

- [ ] Show a progress bar — verify: evidence
`;


// ANVIL-365 fact 6: each fact names the test that proves it, beside it on the facts card (setUpGoal checks that) and in
// the goal's record once accepted.
test('facts show their test names', async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	const sessions: string[] = [];
	try {
		await setUpGoal(page, dir, sessions);
		await page.getByRole('tab', { name: /^Decisions/ }).click();
		await page.getByRole('button', { name: /^Facts/ }).click();
		// Each fact is a card, its test under its words.
		const cards = page.getByTestId('fact-card');
		await expect(cards).toHaveCount(FACT_TESTS.length);
		for (const [i, name] of FACT_TESTS.entries()) await expect(cards.nth(i).getByText(name, { exact: true })).toBeVisible();
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

test('a group runs in its own worktree: steps through /mcp, a manual tick, and its finish goes on to group 2 in the same session', async ({ page }) => {
	test.setTimeout(150_000);
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	await setCommands(page, fake);
	const dir = repo(GROUPS);
	const sessions: string[] = [];
	try {
		await setUpGoal(page, dir, sessions);
		// Why a group can't start yet shows in its body, under the header's actions.
		await expect((await pickGroup(page, 1))).toContainText("Starts in the goal's session when group 1 closes");

		// Start goal: the setup's work session plans group 1, outside plan mode.
		const builder = await startGoal(page, sessions);
		const goal = await goalOf(page);
		await expect(screen(page)).not.toContainText('--permission-mode');

		// Leaving plan mode proposes nothing and has no gate here: propose_steps does. Its plan departs from the goal
		// plan's, so it waits beside the terminal; a denial goes back with the feedback, an approval to the same session.
		await say(page, 'exitplan Make the file first.');
		await expect(screen(page)).toContainText('plan: allow');
		const first = groupPlan(1, ['1'], ['- [ ] Make a file — verify: `test -f made.txt`', '- [ ] Look at it — verify: evidence']);
		await say(page, `tool propose_steps ${JSON.stringify({ markdown: first })}`);
		const draft = page.getByRole('region', { name: 'Proposed draft' });
		await expect(draft.getByTestId('proposal-title')).toHaveText('Draft: group 1');
		await draft.getByRole('button', { name: '+ Overall comment' }).click();
		await typeIn(page, draft, 'Overall comment', 'Say which file.');
		await draft.getByRole('button', { name: 'Save', exact: true }).click();
		await draft.getByRole('button', { name: 'Deny with feedback' }).click();
		await expect(screen(page)).toContainText('answer: denied');
		await expect(screen(page)).toContainText('Say which file.');
		const plan = groupPlan(1, ['1'], ['- [ ] Make made.txt, then look at it — verify: `test -f made.txt`', '- [ ] Look at it — verify: evidence']);
		await say(page, `tool propose_steps ${JSON.stringify({ markdown: plan })}`);
		await draft.getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(draft).toBeHidden();

		// The same session builds the approved plan, its steps beside the terminal.
		await expect(screen(page)).toContainText('answer: approved');
		await expect(screen(page)).toContainText('group-plan.md');
		expect((await (await api(page, 'GoalService/GetGoal', { id: goal })).json()).groups[0].sessionId).toBe(builder);
		const steps = page.getByRole('complementary', { name: 'Steps' });
		await expect(steps.getByTestId('step')).toHaveCount(2);
		await expect(steps.getByTestId('step').first()).toContainText('Make made.txt, then look at it');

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
		await expect(steps.getByTestId('step').nth(1)).toContainText('evidence');
		await say(page, 'deviation The file holds one word');
		await expect(screen(page)).toContainText('answer: recorded.');
		await finishThroughAnvil(page);
		// The goal is the session: group 2 starts in it at once, and it plans and builds that one too.
		await expect(screen(page)).toContainText('Group 2 has started in this session');
		expect(await buildApprovedPlan(page, 2, ['2'], ['- [ ] Show a progress bar — verify: evidence'])).toBe(builder);
		// The session's steps are group 2's now, none of group 1's done ones.
		await expect(steps.getByLabel('done')).toHaveCount(0);
		await expect(steps.getByTestId('step')).toHaveCount(1);
		await expect(steps.getByTestId('step').first()).toContainText('Show a progress bar');

		// The repository has no origin, so group 1's commits are on a Local PR: its merge is what makes the group done,
		// so there is no Group done while it is open. Closed without a merge, Group done ends the group; group 2 goes on.
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await expect((await pickGroup(page, 0))).toContainText('closed');
		await expect((await pickGroup(page, 0))).toContainText('Deviation: The file holds one word');
		await expect((await pickGroup(page, 0))).toContainText('Notes: Adds made.txt.');
		await (await pickGroup(page, 0)).getByTestId('approved-draft').getByText('Approved plan').click();
		await expect((await pickGroup(page, 0)).getByTestId('approved-draft')).toContainText('Make made.txt, then look at it');
		const localPr = (await pickGroup(page, 0)).getByRole('link', { name: /^Local PR / });
		await expect(localPr).toBeVisible();
		await expect((await pickGroup(page, 0)).getByRole('button', { name: 'Group done' })).toHaveCount(0);
		const goalPage = page.url();
		await localPr.click();
		const side = page.getByTestId('pr-sidebar');
		await side.getByRole('button', { name: 'Close', exact: true }).click();
		await side.getByRole('button', { name: 'Close PR' }).click();
		await expect(page.getByTestId('pr-state')).toHaveText('closed');
		await page.goto(goalPage);
		await expect((await pickGroup(page, 0))).toContainText('Its PR was closed without a merge');
		await (await pickGroup(page, 0)).getByRole('button', { name: 'Group done' }).click();
		await expect((await pickGroup(page, 0))).toContainText('done');
		await expect((await pickGroup(page, 1))).toContainText('running');
		await expect((await pickGroup(page, 1)).getByRole('button', { name: 'Open session' })).toBeVisible();
		// Stage bars: the setup's facts then plan, decided by the reader; group 1's plan then build, with its plan's
		// denial and its failed verify, and who decided its plan.
		const setupStages = page.getByTestId('setup-stages');
		await expect(setupStages.getByTestId('stats-total')).toHaveText([/^Facts /, /^Plan /]);
		await expect(setupStages).toContainText('by you');
		const groupStages = (await pickGroup(page, 0)).getByTestId('group-stages');
		await expect(groupStages.getByTestId('stats-total').nth(0)).toHaveText(/^Plan /);
		await expect(groupStages.getByTestId('stats-total').nth(1)).toHaveText(/^Build /);
		await expect((await pickGroup(page, 0)).getByTestId('stage-counts')).toContainText('1 plan denial');
		await expect((await pickGroup(page, 0)).getByTestId('stage-counts')).toContainText('1 failed verify');
		await expect(groupStages).toContainText('plan: denied by you, approved by you');
		// Stats: setup, waiting for the reader, group 1's run (its plan stage included), then group 2's (still running).
		const stats = page.getByTestId('stats');
		await expect(stats.getByTestId('stats-total')).toHaveText([/^Setup /, /^Waiting /, /^Group 1 /, /^Group 2 /]);
		await expect(stats.getByTestId('stats-lead')).toHaveCount(0);
		expect(errors).toEqual([]);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		// Group 2 still runs in group 1's worktree: the first Cancel drops the group, the second ends the session.
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

// ANVIL-365 fact 5: the plan council's challenges go back to the work session, and the card shows each with its
// resolution. The fake CLI's council challenges what the plan's `CHALLENGE: ` lines say.
test('Talk it through on each setup card', async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	const sessions: string[] = [];
	const talk = 'Talk it through';
	try {
		await acceptedFacts(page, dir, sessions);
		const session = page.url();

		// The interview: what is filled in goes as a draft, with the note; unanswered questions stay out.
		await say(page, 'interview');
		const interview = page.getByRole('region', { name: 'Interview' });
		await interview.getByRole('button', { name: 'Use', exact: true }).first().click();
		await interview.getByRole('button', { name: '+ Overall note' }).click();
		await typeIn(page, interview, 'Overall note', 'Stop and regroup');
		await interview.getByRole('button', { name: 'Save', exact: true }).click();
		await interview.getByRole('button', { name: talk }).click();
		await expect(interview).toHaveCount(0);
		await expect(screen(page)).toContainText('answer: talk:');
		await expect(screen(page)).toContainText('Stop and regroup');
		await expect(screen(page)).toContainText('Big ones only');
		await expect(screen(page)).not.toContainText('(skipped)');

		// The goal says so, wherever its state shows.
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await expect(page.getByTestId('goal-state')).toHaveText('talking it through');
		// The row and the next step, in the same words.
		await expect(page.getByText('Your turn: talk it through with the session.')).toHaveCount(2);
		await page.goto(session);

		// The facts: the next card ends the talk; its comment and note go along.
		const changed = [{ id: '1', text: 'made.txt has a title.', automated: true, test: 'checked by hand' }];
		await say(page, `tool propose_facts ${JSON.stringify({ facts: changed })}`);
		const facts = page.getByRole('region', { name: 'Facts' });
		await facts.getByRole('button', { name: 'Comment on fact 1' }).click();
		await typeIn(page, facts, 'Comment', 'Which title');
		await facts.getByRole('button', { name: 'Save', exact: true }).click();
		await facts.getByRole('button', { name: '+ Overall note' }).click();
		await typeIn(page, facts, 'Overall note', 'Is this needed');
		await facts.getByRole('button', { name: 'Save', exact: true }).click();
		await facts.getByRole('button', { name: talk }).click();
		await expect(facts).toHaveCount(0);
		await expect(screen(page)).toContainText('comment: Which title');
		await expect(screen(page)).toContainText('Is this needed');

		// The plan: its overall comment is the note.
		await say(page, 'plan plan.md');
		const plan = page.getByRole('region', { name: 'Proposed plan' });
		await plan.getByRole('button', { name: '+ Overall comment' }).click();
		await typeIn(page, plan, 'Overall comment', 'Why two groups');
		await plan.getByRole('button', { name: 'Save', exact: true }).click();
		await plan.getByRole('button', { name: talk }).click();
		await expect(plan).toHaveCount(0);
		await expect(screen(page)).toContainText('Why two groups');
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await expect(page.getByTestId('goal-state')).toHaveText('talking it through');
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

test('the plan card shows the council', async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const plan = GROUPS.replace('## Group 1', 'CHALLENGE: Nothing proves made.txt is kept.\n\n## Group 1');
	const dir = repo(plan);
	const sessions: string[] = [];
	try {
		await acceptedFacts(page, dir, sessions);
		const card = page.getByRole('region', { name: 'Proposed plan' });
		await say(page, 'plan plan.md');
		await expect(screen(page)).toContainText('- 1: Nothing proves made.txt is kept.');
		await expect(card).toHaveCount(0);

		const resolutions = [{ id: '1', resolution: 'Its verify looks for the file.' }];
		await say(page, `tool propose_plan ${JSON.stringify({ markdown: plan, resolutions })}`);
		const council = card.getByRole('region', { name: 'Plan council' });
		await expect(council.getByTestId('challenge')).toHaveCount(1);
		await expect(council.getByTestId('challenge')).toContainText('1. Nothing proves made.txt is kept.');
		await expect(council.getByTestId('challenge')).toContainText('Resolution: Its verify looks for the file.');
		await card.getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(screen(page)).toContainText('the goal is ready');

		// Kept with the goal's record as a report, not a decision.
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await page.getByRole('tab', { name: /^Decisions/ }).click();
		await page.getByRole('button', { name: 'Council 1', exact: true }).click();
		await expect(page.getByTestId('stage').getByTestId('challenge')).toContainText('Resolution: Its verify looks for the file.');
		await expect(page.getByTestId('stage')).not.toContainText('not decided');
		// Each group is a card, with its size and the facts it makes true.
		await page.getByRole('button', { name: 'Groups 1', exact: true }).click();
		await expect(page.getByTestId('group-card')).toHaveCount(2);
		await expect(page.getByTestId('group-card').first()).toContainText(/2 steps · facts? 1/);
		await expect(page.getByTestId('stage')).not.toContainText('not decided');
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

/** Approves the goal's plan on its card, `pick`ed or as it stands, and opens the goal page. */
async function approvePlan(page: Page, card: ReturnType<Page['getByRole']>) {
	await card.getByRole('button', { name: 'Approve', exact: true }).click();
	await expect(screen(page)).toContainText('the goal is ready');
	await page.getByRole('link', { name: 'Open the goal' }).click();
}

/** What GetGoal answers from now on, `change`d on its way to the page. */
async function changeGoal(page: Page, change: (goal: { groups: Record<string, unknown>[]; waitingPrs?: string[] }) => void) {
	await page.route('**/api/anvil.v1.GoalService/GetGoal', async (route) => {
		const response = await route.fetch();
		const json = await response.json();
		change(json);
		await route.fulfill({ response, json });
	});
	await page.reload();
}

/** A goal whose facts are accepted, on `dir`: `body` runs with the plan's card once `plan.md` is proposed. */
async function withPlanCard(page: Page, dir: string, body: (card: ReturnType<Page['getByRole']>) => Promise<void>) {
	await setCommands(page, fake);
	const sessions: string[] = [];
	try {
		await acceptedFacts(page, dir, sessions);
		await say(page, 'plan plan.md');
		const card = page.getByRole('region', { name: 'Proposed plan' });
		await expect(card).toBeVisible();
		await body(card);
	} finally {
		await page.unrouteAll({ behavior: 'ignoreErrors' });
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
}

/** A plan of `count` groups, the first two with a fact each. */
const planOf = (count: number) =>
	'# Plan: parts\n' +
	Array.from({ length: count }, (_, i) => i + 1)
		.map((n) => `\n## Group ${n}: Part ${n}\n\n${n < 3 ? `Facts: ${n}\n` : ''}Leaves main working: unused. Nothing reads it yet.\n\n- [ ] Write ${n} — verify: evidence\n`)
		.join('');

// ANVIL-430 fact 1.
test('the plan card offers one pull request per group or one for the goal', async ({ page }) => {
	test.setTimeout(180_000);
	const choice = (at: Page | ReturnType<Page['getByRole']>) => at.getByRole('group', { name: 'Pull requests' });
	const per = { name: 'One per group' };
	const whole = { name: 'One for the goal' };
	await withPlanCard(page, repo(planOf(2)), async (card) => {
		await expect(choice(card).getByRole('button', per)).toHaveAttribute('aria-pressed', 'true');
		await choice(card).getByRole('button', whole).click();
		await expect(choice(card).getByRole('button', whole)).toHaveAttribute('aria-pressed', 'true');
		await choice(card).getByRole('button', per).click();
		await approvePlan(page, card);
		// The goal page shows it, and changes it while a group is left to start.
		await expect(choice(page).getByRole('button', per)).toHaveAttribute('aria-pressed', 'true');
		await choice(page).getByRole('button', whole).click();
		await expect(choice(page).getByRole('button', whole)).toHaveAttribute('aria-pressed', 'true');
		await page.reload();
		await expect(choice(page).getByRole('button', whole)).toHaveAttribute('aria-pressed', 'true');
		await choice(page).getByRole('button', per).click();
		await expect(choice(page).getByRole('button', per)).toHaveAttribute('aria-pressed', 'true');

		// The choice fits its panel.
		expect(await choice(page).evaluate((el) => el.getBoundingClientRect().right <= el.closest('[data-testid="goal-prs"]')!.getBoundingClientRect().right)).toBe(true);

		// A step: what it does, then its details, with `code` drawn as code.
		await changeGoal(page, (goal) => {
			goal.groups[0].steps = [{ id: '1.1', text: 'Bring `a.b: c` in as it is: the app never builds it. It has a `README.md`', verify: 'npm test' }];
		});
		const step = page.getByTestId('step');
		await expect(step.locator('code')).toHaveText(['a.b: c', 'README.md', 'npm test']);
		await expect(step.getByText('the app never builds it. It has a')).toHaveText('the app never builds it. It has a README.md');
		await page.unrouteAll({ behavior: 'wait' });
		// Every group closed: the choice is only shown. Each says what its pull request waits on, and that it is large.
		const large = 'This pull request has 5,001 changed lines, over 5,000.';
		await changeGoal(page, (goal) => {
			goal.waitingPrs = ['local:/r#7', 'local:/r#8'];
			goal.groups.forEach((g, i) => Object.assign(g, { state: 'closed', prUrl: goal.waitingPrs![i], prOpen: true, largePr: i ? large : '' }));
		});
		await expect(page.getByTestId('goal-prs')).toContainText('One per group');
		await expect(choice(page)).toHaveCount(0);
		const one = await pickGroup(page, 0);
		await expect(one).toContainText('Local PR #7');
		await expect(one.getByTestId('group-waits')).toContainText('the next to merge');
		await expect(one.getByTestId('group-large-pr')).toHaveCount(0);
		const two = await pickGroup(page, 1);
		await expect(two.getByTestId('group-waits')).toHaveText('Its PR merges after #7.');
		await expect(two.getByTestId('group-large-pr')).toHaveText(large);
	});
	await withPlanCard(page, repo('# Plan: one\n\n## Group 1: All\n\nFacts: 1, 2\n\n- [ ] Write it — verify: evidence\n'), async (card) => {
		await expect(choice(card)).toHaveCount(0);
		await approvePlan(page, card);
		await expect(page.getByTestId('goal-state')).toHaveText('not started');
		await expect(page.getByTestId('goal-prs')).toHaveCount(0);
	});
});

// ANVIL-430 fact 16.
test('one pull request for three or more groups warns on the plan card', async ({ page }) => {
	test.setTimeout(180_000);
	for (const count of [2, 3])
		await withPlanCard(page, repo(planOf(count)), async (card) => {
			const warning = card.getByTestId('one-pr-warning');
			await expect(warning).toHaveCount(0);
			await card.getByRole('button', { name: 'One for the goal' }).click();
			if (count === 2) await expect(card).toContainText('Nothing merges before the last group.');
			else await expect(warning).toContainText('All 3 groups land in one pull request');
			await expect(warning).toHaveCount(count - 2);
			await approvePlan(page, card);
			await expect(page.getByRole('button', { name: 'One for the goal' })).toHaveAttribute('aria-pressed', 'true');
		});
});

// ANVIL-430 fact 15.
// ANVIL-457: the page shows what Anvil's database holds; the forge is asked beside it.
test('a goal page shows and accepts a correction while its merge check hangs', async ({ page }) => {
	test.setTimeout(120_000);
	await withPlanCard(page, repo(planOf(2)), async (card) => {
		await approvePlan(page, card);
		const heading = page.getByRole('heading', { level: 1 });
		await expect(heading).toBeVisible();
		const id = new URL(page.url()).searchParams.get('id')!;
		expect((await api(page, 'GoalService/AddCorrection', { id, text: 'Use a spinner.', replaces: 'Write 1' })).ok()).toBe(true);

		// A forge that never answers, until `merge`.
		let merged = false;
		let merge = () => {};
		const forge = new Promise<void>((done) => (merge = done));
		await page.route('**/api/anvil.v1.GoalService/CheckGoalMerges', async (route) => {
			await forge;
			await route.fulfill({ json: {} });
		});
		await changeGoal(page, ({ groups }) => {
			Object.assign(groups[0], merged ? { state: 'done', doneBy: 'merge' } : { state: 'closed', prUrl: 'local:/r#7', prOpen: true });
		});
		const checking = page.getByText('Checking its pull requests…');
		await expect(heading).toBeVisible();
		await expect(checking).toBeVisible();

		// Until the first read answers, the page says it is loading.
		let answer = () => {};
		const hold = async () => {
			const held = new Promise<void>((done) => (answer = done));
			await page.route('**/api/anvil.v1.GoalService/GetGoal', async (route) => {
				await held;
				await route.fallback();
			});
		};
		await hold();
		await page.reload();
		await expect(page.getByText('Loading goal…')).toBeVisible();
		answer();
		await expect(heading).toBeVisible();
		await expect(page.getByText('Loading goal…')).toHaveCount(0);

		// Accept: the goal stays on screen while it is read again, and nothing waits for the check.
		await page.getByRole('tab', { name: /^Decisions/ }).click();
		await page.getByRole('button', { name: 'Corrections 1', exact: true }).click();
		await hold();
		const accepted = page.waitForResponse('**/api/anvil.v1.GoalService/AcceptCorrection');
		await page.getByTestId('correction').getByRole('button', { name: 'Accept' }).click();
		expect((await accepted).ok()).toBe(true);
		await expect(heading).toBeVisible();
		await expect(page.getByTestId('correction')).toBeVisible();
		answer();
		await expect(page.getByTestId('correction')).toContainText('Accepted: review sessions check this wording.');
		await expect(checking).toBeVisible();

		// The check ends: the page reads the goal again and shows the merge.
		merged = true;
		merge();
		await expect(checking).toHaveCount(0);
		await page.getByRole('tab', { name: /^Progress/ }).click();
		await expect(await pickGroup(page, 0)).toContainText('done');
	});
});

test('End goal says which groups stay on main', async ({ page }) => {
	test.setTimeout(120_000);
	await withPlanCard(page, repo(planOf(4)), async (card) => {
		await approvePlan(page, card);
		const end = page.getByRole('button', { name: 'End goal here…' });
		const keeps = page.getByRole('form', { name: 'End goal' }).getByTestId('end-keeps');
		await end.click();
		await expect(page.getByRole('form', { name: 'End goal' })).toBeVisible();
		// Group 1's pull request is open from the plan's approval; nothing merged yet.
		await expect(keeps.getByRole('link')).toHaveCount(1);
		await expect(keeps).not.toContainText('Merged already');

		await changeGoal(page, ({ groups }) => {
			Object.assign(groups[0], { state: 'done', doneBy: 'merge', prUrl: 'local:/r#7' });
			Object.assign(groups[1], { state: 'done', doneBy: 'reader' });
			Object.assign(groups[2], { state: 'closed', prUrl: 'local:/r#8', prOpen: true });
			Object.assign(groups[3], { state: 'running', prUrl: 'local:/r#9', prOpen: true });
		});
		await end.click();
		await expect(keeps.getByRole('listitem')).toHaveText(['Group 1: Part 1']);
		await expect(keeps).toContainText('Merged already, and staying on the default branch');
		await expect(keeps.getByRole('link')).toHaveText(['Local PR #8', 'Local PR #9']);
	});
});

// ANVIL-365 facts 12 and 13: after the last group the work session's final_gate shows on the goal page while it runs,
// with Stop, then under Decisions with each fact's result and the verdicts on what it found.
test('the goal page shows the final gate', async ({ page }) => {
	test.setTimeout(150_000);
	await setCommands(page, fake);
	// The step names fact 1's test, so the gate runs it; it passes without the goal's change too, which is a finding.
	const step = '- [ ] Make made.txt — verify: `sleep 4; echo "a 2,000 line diff scrolls smoothly"`';
	const dir = repo(`# Plan: a file\n\n## Group 1: The file\n\nFacts: 1, 2\n\n${step}\n`);
	const sessions: string[] = [];
	try {
		await setUpGoal(page, dir, sessions);
		await startGoal(page, sessions);
		await buildApprovedPlan(page, 1, ['1', '2'], [step]);
		await say(page, 'make made.txt');
		await say(page, 'commit Add made.txt');
		await expect(screen(page)).toContainText('committed');
		await say(page, 'step 1.1');
		await expect(screen(page)).toContainText('answer: passed');
		await finishThroughAnvil(page);
		await expect(screen(page)).toContainText('Now call final_gate');
		const session = page.url();
		await say(page, 'gate');
		const beside = page.getByTestId('finishing');
		await expect(beside).toContainText("final_gate: running each fact's test");
		await page.getByRole('link', { name: 'Open the goal' }).click();
		const status = page.getByTestId('finish-status');
		await expect(status).toContainText("final_gate: running each fact's test");
		await expect(status.getByRole('button', { name: 'Stop' })).toBeVisible();
		await expect(status).toHaveCount(0, { timeout: 30_000 });
		await expect(page.getByTestId('goal-ready')).toContainText('The session is running the final checks.');
		// Built, it says what it waits for, here and in the Goals list: never "ready".
		await expect(page.getByTestId('goal-state')).toHaveText('final checks');
		const url = page.url();
		await page.goto('/goals');
		await expect(page.locator(`[data-testid="goal-row"][href*="${new URL(url).searchParams.get('id')}"]`)).toContainText('final checks');
		await page.goto(url);

		// What it found, then the verdicts: with nothing to fix, the next call passes.
		await page.getByRole('tab', { name: /^Decisions/ }).click();
		await page.getByRole('button', { name: 'Final gate 1', exact: true }).click();
		const stage = page.getByTestId('stage');
		await expect(stage).toContainText('passes at the head, passes at the base');
		await expect(stage).toContainText('checked by hand');
		await expect(stage).toContainText('Not needed: the pull request has one group');
		await page.goto(session);
		await say(page, 'verdicts Fact 1: Intended, a stand-in test.');
		await expect(screen(page)).toContainText('call final_gate again');
		await say(page, 'gate');
		await expect(screen(page)).toContainText('answer: passed');
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await expect(page.getByTestId('goal-ready')).toContainText('The session is running the final checks.');
		await page.getByRole('tab', { name: /^Decisions/ }).click();
		await page.getByRole('button', { name: 'Final gate 1', exact: true }).click();
		await expect(stage).toContainText('Fact 1: Intended, a stand-in test.');
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

// A group plan that is the goal plan's own, word for word, is approved at once as Anvil's: no card waits. One that
// changes a step waits beside the terminal for a decision.
test("a group plan that departs waits for a decision; the goal plan's own is approved at once, with no card", async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	const sessions: string[] = [];
	try {
		await setUpGoal(page, dir, sessions);
		await startGoal(page, sessions);
		const facts = '- Fact 1: A 2,000 line diff scrolls smoothly. — proved by: 1.1\n';
		const plan = (step: string) =>
			`## Context\n\nThe repository as it is.\n\n## Facts\n\n${facts}\n## Steps\n\n${step}\n\n## Risks\n\nNone.\n`;
		const draft = page.getByRole('region', { name: 'Proposed draft' });

		// A changed step: the plan waits, and the session with it.
		await say(page, `tool propose_steps ${JSON.stringify({ markdown: plan('- [ ] Render only the rows in view — verify: `true`') })}`);
		await expect(draft.getByTestId('proposal-title')).toHaveText('Draft: group 1');
		await expect(screen(page)).not.toContainText("your plan's steps");
		await draft.getByRole('button', { name: '+ Overall comment' }).click();
		await typeIn(page, draft, 'Overall comment', 'Keep the goal plan\'s step.');
		await draft.getByRole('button', { name: 'Save', exact: true }).click();
		await draft.getByRole('button', { name: 'Deny with feedback' }).click();
		await expect(screen(page)).toContainText('answer: denied');

		// The goal plan's own step and fact: approved at once, no card, its steps beside the terminal.
		await say(page, `tool propose_steps ${JSON.stringify({ markdown: plan('- [ ] Render only the visible rows — verify: `true`') })}`);
		await expect(screen(page)).toContainText('answer: approved');
		await expect(draft).toHaveCount(0);
		await expect(page.getByRole('complementary', { name: 'Steps' }).getByTestId('step')).toContainText(['Render only the visible rows']);
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await expect((await pickGroup(page, 0)).getByTestId('group-stages')).toContainText('plan: denied by you, approved by Anvil');
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

// A step's approved verify is wrong: the session's corrected command waits on the same card, decided like a plan.
test("a step's corrected verify is denied, then approved, from its card", async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	const sessions: string[] = [];
	try {
		await setUpGoal(page, dir, sessions);
		await startGoal(page, sessions);
		const plan = groupPlan(1, ['1'], ['- [ ] Render only the visible rows — verify: `true`']);
		await say(page, `tool propose_steps ${JSON.stringify({ markdown: plan })}`);
		await expect(page.getByRole('complementary', { name: 'Steps' }).getByTestId('step')).toContainText(['Render only the visible rows']);

		const correct = (verify: string) => say(page, `tool correct_verify ${JSON.stringify({ step: '1.1', verify, reason: 'It checks nothing.' })}`);
		const card = page.getByRole('region', { name: 'Proposed verify correction' });
		await correct('test -f b.txt');
		await expect(card.getByTestId('proposal-title')).toHaveText('Verify: step 1.1');
		await card.getByRole('button', { name: '+ Overall comment' }).click();
		await typeIn(page, card, 'Overall comment', 'The file is a.txt.');
		await card.getByRole('button', { name: 'Save', exact: true }).click();
		await card.getByRole('button', { name: 'Deny with feedback' }).click();
		await expect(card).toHaveCount(0);
		await expect(screen(page)).toContainText('The file is a.txt.');

		await correct('test -f a.txt');
		await expect(card.getByTestId('proposal-body')).toContainText('test -f a.txt');
		await card.getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(card).toHaveCount(0);
		const goal = await goalOf(page);
		await expect.poll(async () => JSON.stringify(await (await api(page, 'GoalService/GetGoal', { id: goal })).json())).toContain('"verify":"test -f a.txt"');
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

test('One-shot from the issue page: a goal of one group whose session proposes its steps before it works', async ({ page }) => {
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
		await page.getByRole('group', { name: 'Type' }).getByRole('button', { name: 'Work' }).click();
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
		await expect(approved.getByTestId('issue-progress')).toHaveText('Saved in Anvil.');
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

		// The goal's work session, outside Claude Code's plan mode and with no steps beside it: it proposes the plan,
		// then builds it there, the steps beside it.
		await toSessionPage(page);
		sessions.push(sessionId(page));
		await expect(screen(page)).not.toContainText('--permission-mode');
		await expect(page.getByRole('complementary', { name: 'Steps' })).toHaveCount(0);
		expect(await buildApprovedPlan(page, 1, [], ['- [ ] Write README.md — verify: `test -f README.md`'])).toBe(sessions.at(-1));
		await expect(page.getByRole('complementary', { name: 'Steps' })).toContainText('Write README.md');

		// Listed on the Issues board, and on the issue page, which hides the split button while it is in progress.
		await page.getByRole('link', { name: 'Issues', exact: true }).first().click();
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

test('the issue page and Continue run the picked pi model', async ({ page }) => {
	await setCommands(page, fake);
	const dir = repo();
	const sessions: string[] = [];
	try {
		expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
		const made = await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Pick a model', body: 'B.' })).json();
		await page.goto(`/local/issue?id=${encodeURIComponent(made.issue.id)}`);
		const model = combobox(page, 'pi model');
		const pick = async (item: RegExp) => {
			await page.getByRole('button', { name: 'More choices' }).click();
			await page.getByRole('menuitem', { name: item }).click();
		};
		// No picker with Claude Code; with pi it shows, for a goal and for a one-shot.
		await expect(page.getByRole('button', { name: 'Set up goal with Claude Code' })).toBeVisible();
		await expect(model).toHaveCount(0);
		await pick(/^pi/);
		await expect(page.getByRole('button', { name: 'Set up goal with pi' })).toBeVisible();
		await expect(model).toHaveText("pi's default");
		await pick(/^One-shot/);
		await choose(page, 'pi model', 'local/fast');
		await page.getByRole('button', { name: 'One-shot with pi' }).click();
		await toSessionPage(page);
		sessions.push(sessionId(page));
		await expect(screen(page)).toContainText(/argv:--model\|local\/fast\|/);

		// The goal ended, a new one continues it on another model.
		const goal = await goalOf(page);
		expect((await api(page, 'GoalService/EndGoal', { id: goal, reason: 'Another model' })).ok()).toBe(true);
		await page.goto(`/local/goal?id=${encodeURIComponent(goal)}`);
		await expect(page.getByRole('button', { name: 'Continue as new goal with pi' })).toBeVisible();
		await expect(model).toHaveText("pi's default");
		await pick(/^Claude Code/);
		await expect(model).toHaveCount(0);
		await pick(/^pi/);
		await choose(page, 'pi model', 'local/plain');
		await page.getByRole('button', { name: 'Continue as new goal with pi' }).click();
		await toSessionPage(page);
		sessions.push(sessionId(page));
		await expect(screen(page)).toContainText(/argv:--model\|local\/plain\|/);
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
/** The comments posted on the goal's PR: none, a group's report stays on the goal page. */
const comments: string[] = [];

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
		if (req.method === 'POST' && path === '/api/v1/repos/rh/anvil/issues/1/comments') {
			let raw = '';
			req.on('data', (c) => (raw += c));
			req.on('end', () => {
				const { body } = JSON.parse(raw) as { body: string };
				comments.push(body);
				json({ id: comments.length, body, user: { login: 'me' }, created_at: '2026-12-13T00:00:00Z', updated_at: '2026-12-13T00:00:00Z' }, 201);
			});
			return;
		}
		if (path === '/api/v1/repos/rh/anvil/statuses/head-sha') return json([]);
		// CI is green at every other commit.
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
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(forge);
	await settingsSaved(page);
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
		await startGoal(page, sessions);
		const goal = await goalOf(page);
		const builder = await buildApprovedPlan(page, 1, ['1'], [
			'- [ ] Make made.txt — verify: `test -f made.txt`',
			'- [ ] Look at it — verify: evidence',
		]);
		await say(page, 'make made.txt');
		await say(page, 'commit Add made.txt');
		await expect(screen(page)).toContainText('committed');
		await say(page, 'step 1.1');
		await expect(screen(page)).toContainText('answer: passed');
		const steps = page.getByRole('complementary', { name: 'Steps' });
		await steps.getByRole('checkbox', { name: /1\.2 Look at it/ }).check();
		await finishThroughAnvil(page);
		await expect(screen(page)).toContainText('finished: no tests ran');
		// The goal is the session: group 2 starts in it at once, and it plans and builds that one too.
		await expect(screen(page)).toContainText('Group 2 has started in this session');
		expect(await buildApprovedPlan(page, 2, ['2'], ['- [ ] Write b.txt beside made.txt — verify: evidence'])).toBe(builder);

		// One PR for the goal, opened when group 1 started (`WIP:` while group 2 runs). Its description is a
		// placeholder, and group 1's close posted no comment: its checkpoint and verdicts stay on the goal page.
		expect(pulls).toHaveLength(1);
		expect(String(pulls[0].title)).toBe('WIP: Add the file');
		const branch = String(pulls[0].head);
		expect(pulls[0].base).toBe('main');
		expect(String(pulls[0].body)).not.toContain('## Checkpoints');
		expect(String(pulls[0].body)).not.toContain('## Groups');
		expect(comments).toHaveLength(0);
		expect(git(bare, 'rev-parse', branch)).toBe(git(dir, 'rev-parse', branch));
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await expect((await pickGroup(page, 0))).toContainText('closed');
		await expect((await pickGroup(page, 0)).getByRole('link', { name: 'PR' })).toHaveAttribute('href', `${forge}/rh/anvil/pulls/1`);
		// A checkpoint, under Decisions: its group as a tag, then its verdicts.
		await page.getByRole('tab', { name: /^Decisions/ }).click();
		await page.getByRole('button', { name: /^Checkpoints/ }).click();
		await expect(page.getByTestId('stage')).toContainText('group 1');
		await expect(page.getByTestId('stage')).toContainText(VERDICTS);
		await page.getByRole('tab', { name: /^Progress/ }).click();
		await expect((await pickGroup(page, 0))).toContainText("Its commits are on the goal's PR");
		// Closed on an open PR: its merge makes it done, so there is nothing to click; group 2 still runs.
		await expect((await pickGroup(page, 0)).getByRole('button', { name: 'Group done' })).toHaveCount(0);
		await expect(page.getByTestId('goal-ready')).toHaveCount(0);
		// Group 2: the same PR and the same session, and each group's plan on the page.
		await expect((await pickGroup(page, 1))).toContainText('running');
		await expect((await pickGroup(page, 1)).getByRole('link', { name: 'PR' })).toHaveAttribute('href', `${forge}/rh/anvil/pulls/1`);
		const got = await (await api(page, 'GoalService/GetGoal', { id: goal })).json();
		expect(got.groups.map((g: { sessionId: string }) => g.sessionId)).toEqual([builder, builder]);
		await expect((await pickGroup(page, 0)).getByTestId('approved-draft')).toContainText('Approved plan');
		await (await pickGroup(page, 1)).getByTestId('approved-draft').getByText('Approved plan').click();
		await expect((await pickGroup(page, 1)).getByTestId('approved-draft')).toContainText('Write b.txt beside made.txt');

		// Its CI finished: the watcher (every minute) records it, and the goal page lists it under the group.
		await expect((await pickGroup(page, 0)).getByTestId('group-history')).toHaveCount(0);
		ciFailed = true;
		await expect(async () => {
			await page.reload();
			await expect((await pickGroup(page, 0)).getByTestId('group-history')).toContainText('CI failed on #1: test', { timeout: 1000 });
		}).toPass({ timeout: 90_000 });

		// Group 2's work lands elsewhere (Group done): every group is in, so the goal's PR waits for its final gate, and the
		// closed group on it has nothing to click.
		await (await pickGroup(page, 1)).getByRole('button', { name: 'Group done' }).click();
		await expect((await pickGroup(page, 1))).toContainText('done');
		await expect(page.getByTestId('goal-ready')).toContainText('PR #1 · The session is running the final checks.');
		await expect(page.getByTestId('goal-ready').getByRole('link', { name: 'PR #1' })).toHaveAttribute('href', `${forge}/rh/anvil/pulls/1`);
		await expect((await pickGroup(page, 0))).not.toContainText('The next group starts');
		await expect((await pickGroup(page, 0)).getByRole('button', { name: 'Group done' })).toHaveCount(0);

		// Merged: the next read shows group 1 done, and nothing waits on the PR.
		merged = true;
		await page.reload();
		await expect((await pickGroup(page, 0))).toContainText('done');
		await expect(page.getByTestId('goal-ready')).toHaveCount(0);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await api(page, 'AuthService/ClearToken', {});
		await setCommands(page, '');
	}
});

// The session's words are its report, never "Output": that is a run Anvil made, and a step without one says so.
test('a step ticked with evidence shows the run behind it', async ({ page }) => {
	test.setTimeout(150_000);
	await setCommands(page, fake);
	const dir = repo(GROUPS);
	mkdirSync(join(dir, 'scripts'));
	writeFileSync(join(dir, 'scripts/in-container.sh'), '#!/bin/sh\nexec "$@"\n', { mode: 0o755 });
	const sessions: string[] = [];
	try {
		await setUpGoal(page, dir, sessions);
		await startGoal(page, sessions);
		await buildApprovedPlan(page, 1, ['1'], ['- [ ] Try it — verify: evidence', '- [ ] Look at it — verify: evidence', '- [ ] Make made.txt — verify: `echo verified`', '- [ ] Pass it by — verify: `false`']);
		await say(page, 'tool run_tests {"command":"echo it-$((1 + 1))-ran"}');
		await expect(screen(page)).toContainText('it-2-ran');
		await say(page, 'tool complete_step {"id":"1.1","evidence":"I tried it."}');
		await expect(screen(page)).toContainText('step 1.1 is ticked');
		await say(page, 'tool complete_step {"id":"1.2","evidence":"I looked."}');
		await expect(screen(page)).toContainText('step 1.2 is ticked');
		await say(page, 'step 1.3');
		await expect(screen(page)).toContainText('step 1.3 is ticked');
		// Its verify can't pass: the reader ticks it, with the reason.
		const beside = page.getByRole('complementary', { name: 'Steps' });
		// The panel follows the terminal by up to 2 s: until it shows 1.3 done, its button is 1.3's, and that tick is refused.
		await expect(beside.getByLabel('done')).toHaveCount(3);
		await beside.getByRole('button', { name: 'Tick with a reason…' }).click();
		const tick = beside.getByRole('button', { name: 'Tick', exact: true });
		await expect(tick).toBeDisabled();
		await beside.getByLabel("Why its verify can't pass").fill('Wrong here');
		await tick.click();
		await expect(beside.getByLabel('done')).toHaveCount(4);

		await page.getByRole('link', { name: 'Open the goal' }).click();
		const steps = (await pickGroup(page, 0)).getByTestId('step');
		const [tried, looked, made] = [steps.nth(0), steps.nth(1), steps.nth(2)];
		await expect(steps.nth(3)).toContainText('Ticked by you: Wrong here');
		await expect(tried.locator('summary')).toHaveText(["The session's report", 'Output']);
		await expect(tried).toContainText('echo it-$((1 + 1))-ran passed');
		await expect(tried).not.toContainText('No test run recorded');
		await tried.getByText('Output', { exact: true }).click();
		await expect(tried.locator('pre').nth(1)).toContainText('it-2-ran');
		await expect(looked.locator('summary')).toHaveText(["The session's report"]);
		await expect(looked).toContainText('No test run recorded');
		await expect(made.locator('summary')).toHaveText(['Output']);
		await expect(made).not.toContainText('No test run recorded');
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

// ANVIL-369: the reader who only wants to restart the CLI has Restart, which leaves the group alone. Dropping the group is
// named for it and asks first, on the session's page and in the console.
test('Restart keeps a running group, and Cancel group asks first', async ({ page }) => {
	test.setTimeout(150_000);
	await setCommands(page, fake);
	const dir = repo(GROUPS);
	const sessions: string[] = [];
	try {
		await setUpGoal(page, dir, sessions);
		await startGoal(page, sessions);
		const goal = await goalOf(page);
		await buildApprovedPlan(page, 1, ['1'], ['- [ ] Make made.txt — verify: `test -f made.txt`', '- [ ] Look at it — verify: evidence']);
		await say(page, 'make made.txt');
		await say(page, 'commit Add made.txt');
		await expect(screen(page)).toContainText('committed');
		await say(page, 'step 1.1');
		await expect(screen(page)).toContainText('answer: passed');
		const steps = page.getByRole('complementary', { name: 'Steps' });
		await expect(steps.getByLabel('done')).toHaveCount(1);
		const groupState = async () => (await (await api(page, 'GoalService/GetGoal', { id: goal })).json()).groups[0].state;

		// The session's page: the conversation comes back in the same view, the step still ticked.
		await page.getByRole('button', { name: 'Restart', exact: true }).click();
		await expect(screen(page)).toContainText('--resume|');
		await say(page, 'still here');
		await expect(screen(page)).toContainText('you said: still here');
		await expect(steps.getByLabel('done')).toHaveCount(1);
		expect(await groupState()).toBe('running');

		await expect(page.getByRole('button', { name: 'Cancel', exact: true })).toHaveCount(0);
		const sheet = page.getByRole('dialog', { name: 'Cancel group 1?' });
		await page.getByRole('button', { name: 'Cancel group 1' }).click();
		await expect(sheet).toContainText('every commit and uncommitted change');
		await expect(sheet).toContainText('its ticked steps (1 of 2)');
		await sheet.getByRole('button', { name: 'Keep group' }).click();
		await expect(sheet).toBeHidden();
		expect(await groupState()).toBe('running');

		// The console.
		await page.goto('/local');
		const dock = page.getByTestId('repo-side-panel');
		const opener = page.getByRole('button', { name: 'Open the console' });
		await expect(dock.filter({ visible: true }).or(opener)).toBeVisible();
		if (await opener.isVisible()) await opener.click();
		await expect(screen(page)).toContainText('still here');
		await dock.getByRole('button', { name: 'Restart', exact: true }).click();
		await expect(screen(page)).not.toContainText('still here');
		await expect(screen(page)).toContainText('--resume|');
		expect(await groupState()).toBe('running');
		await dock.getByRole('button', { name: 'Cancel group 1' }).click();
		await sheet.getByRole('button', { name: 'Cancel group 1' }).click();
		await expect.poll(groupState).toBe('not_started');
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

// ANVIL-390: a goal's setup leaves its session with the next step: its header says the goal is ready and starts it here.
test("a ready goal's session offers Start goal", async ({ page }) => {
	test.setTimeout(150_000);
	await setCommands(page, fake);
	const dir = repo(GROUPS);
	const sessions: string[] = [];
	try {
		await setUpGoal(page, dir, sessions);
		const goal = new URL(page.url()).searchParams.get('id')!;
		const id = sessions.at(-1)!;
		const group = async () => (await (await api(page, 'GoalService/GetGoal', { id: goal })).json()).groups[0];
		const { issueId } = (await (await api(page, 'GoalService/GetGoal', { id: goal })).json()).goal;

		// The console, on a page of its own: the goal's state, linked, and both ways on.
		await page.goto('/local');
		const dock = page.getByTestId('repo-side-panel');
		const opener = page.getByRole('button', { name: 'Open the console' });
		await expect(dock.filter({ visible: true }).or(opener)).toBeVisible();
		if (await opener.isVisible()) await opener.click();
		const link = new RegExp(`/local/goal\\?id=${goal}`);
		await expect(dock.getByRole('link', { name: 'Goal ready · not started' })).toHaveAttribute('href', link);
		const start = { name: 'Start goal', exact: true };
		await expect(dock.getByRole('button', start)).toBeVisible();
		await expect(dock.getByRole('button', { name: 'Add to queue' })).toBeVisible();
		// Cancel says what ends and what stays, and asks.
		const sheet = page.getByRole('dialog', { name: 'Cancel this session?' });
		await dock.getByRole('button', { name: 'Cancel', exact: true }).click();
		await expect(sheet).toContainText("This session ends. Its goal, the goal's plan and its place in the work queue stay.");
		await expect(sheet).toContainText('makes a new session, without this conversation, unless you Resume this one first');
		await sheet.getByRole('button', { name: 'Keep session' }).click();
		await expect(sheet).toBeHidden();
		// Queued, the queue starts it: neither button is offered.
		expect((await api(page, 'IssueService/SetIssueReady', { id: issueId, ready: true })).ok()).toBe(true);
		await dock.getByRole('button', { name: 'Add to queue' }).click();
		await expect(dock.getByRole('link', { name: 'In the work queue' })).toHaveAttribute('href', /\/work$/);
		await expect(dock.getByRole('button', start)).toHaveCount(0);
		await expect(dock.getByRole('button', { name: 'Add to queue' })).toHaveCount(0);
		await dock.getByRole('button', { name: 'Collapse Console' }).click();

		// The session's page says the same, and starts group 1 in this session once it is out of the queue.
		await page.goto(`/local/terminal?id=${encodeURIComponent(id)}`);
		await expect(page.getByRole('link', { name: 'In the work queue' })).toBeVisible();
		await expect(page.getByRole('button', start)).toHaveCount(0);
		expect((await api(page, 'WorkService/RemoveWork', { issueId })).ok()).toBe(true);
		await expect(page.getByRole('link', { name: 'Goal ready · not started' })).toHaveAttribute('href', link);
		await expect(page.getByRole('button', { name: 'Add to queue' })).toBeVisible();
		await page.getByRole('button', { name: 'Cancel', exact: true }).click();
		await expect(sheet).toContainText('This session ends.');
		await sheet.getByRole('button', { name: 'Keep session' }).click();
		expect((await group()).state).toBe('not_started');
		await page.getByRole('button', start).click();
		await expect(screen(page)).toContainText(/\[Anvil\] Group 1 of \S+ started/);
		expect(await group()).toMatchObject({ state: 'running', sessionId: id });
		await expect(page.getByRole('button', { name: 'Cancel group 1' })).toBeVisible();
		await expect(page.getByRole('button', start)).toHaveCount(0);
		await expect(page.getByRole('link', { name: 'Goal ready · not started' })).toHaveCount(0);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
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

// ANVIL-485: one remark doesn't send accepted facts back. They are accepted with it, the plan is next, and Decisions
// shows the remark under them. The phone's is phone-goal.spec.ts.
test('facts are accepted with feedback', async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	const json = async (method: string, data: object) => {
		const r = await api(page, method, data);
		expect(r.ok(), `${method}: ${await r.text()}`).toBe(true);
		return r.json();
	};
	await json('LocalService/AddRepo', { path: dir });
	const { issue } = await json('IssueService/CreateIssue', { cwd: dir, title: 'Faster reviews', body: 'Reviews of big PRs are slow.', type: 'work' });
	const id = (await json('GoalService/StartSetup', { issueId: issue.id, kind: 'claude' })).sessionId as string;
	try {
		await page.goto(`/local/terminal?id=${encodeURIComponent(id)}`);
		await expect(screen(page)).toContainText('ready');
		await say(page, 'facts');
		const facts = page.getByRole('region', { name: 'Facts' });
		const accept = facts.getByRole('button', { name: 'Accept with feedback' });
		const sendBack = facts.getByRole('button', { name: 'Send for revision' });
		await facts.getByRole('button', { name: 'Comment on fact 2' }).click();
		await typeIn(page, facts, 'Comment', 'Keep the bar thin');
		await facts.getByRole('button', { name: 'Save', exact: true }).click();
		// A fact not decided yet: only back.
		await facts.getByRole('button', { name: 'Accept fact 1', exact: true }).last().click();
		await expect(facts.getByTestId('accepted')).toHaveText('1/2 accepted');
		await expect(sendBack).toBeVisible();
		await expect(accept).toHaveCount(0);

		await facts.getByRole('button', { name: 'Accept all' }).click();
		await expect(sendBack).toBeVisible();
		await expect(accept).toBeVisible();
		await accept.click();
		await expect(facts).toHaveCount(0);
		await expect(screen(page)).toContainText('answer: accepted');
		await expect(screen(page)).toContainText('Keep the bar thin');

		// The facts are done: the plan is taken, and the remark stays with them.
		await say(page, 'plan plan.md');
		await expect(page.getByRole('region', { name: 'Proposed plan' })).toBeVisible();
		const goal = ((await json('GoalService/ListGoals', {})).goals as { id: string; issueId: string }[]).find((g) => g.issueId === issue.id)!;
		await page.goto(`/local/goal?id=${goal.id}`);
		await page.getByRole('tab', { name: /^Decisions/ }).click();
		await page.getByRole('button', { name: 'Facts 1', exact: true }).click();
		await expect(page.getByTestId('stage')).toContainText('approved with feedback');
		await expect(page.getByTestId('facts-feedback')).toContainText('Keep the bar thin');
	} finally {
		await api(page, 'TerminalService/CancelSession', { id });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

// ANVIL-451: a goal the repository session sets up. No work session starts; its card is decided on the goal page or
// beside the terminal, and End goal takes a second one away with its card.
test('the repository session sets a goal up', async ({ page }) => {
	test.setTimeout(150_000);
	await setCommands(page, fake);
	const dir = repo(GROUPS);
	const json = async (method: string, data: object) => {
		const r = await api(page, method, data);
		expect(r.ok(), `${method}: ${await r.text()}`).toBe(true);
		return r.json();
	};
	const id = (await json('TerminalService/StartTerminal', { kind: 'claude', cwd: dir, purpose: 'repo' })).session.id as string;
	const terminal = `/local/terminal?id=${encodeURIComponent(id)}`;
	const FACTS = [1, 2].map((n) => ({ id: `${n}`, text: `Fact ${n} holds.`, automated: false, test: 'checked by hand' }));
	const newGoal = async (title: string) => {
		const { issue } = await json('IssueService/CreateIssue', { cwd: dir, title, body: 'It is missing.', type: 'work' });
		await say(page, `tool goal_create ${JSON.stringify({ issue: issue.id, set_up_here: true })}`);
		const listed = async () => ((await json('GoalService/ListGoals', {})).goals ?? []).find((x: { issueId: string }) => x.issueId === issue.id);
		await expect.poll(async () => (await listed())?.setupBy).toBe('GOAL_SETUP_BY_REPOSITORY');
		return (await listed()).id as string;
	};
	const goalNow = async (goal: string) => (await json('GoalService/GetGoal', { id: goal })).goal;
	const here = page.getByTestId('goal-set-up-here');
	// The console, when it is open, shows the same card beside its terminal.
	const card = page.getByTestId('goal-card');
	const facts = card.getByRole('region', { name: 'Facts' });
	try {
		await page.goto(terminal);
		await expect(screen(page)).toContainText('ready');
		const goal = await newGoal('One file is missing');
		await say(page, `tool propose_facts ${JSON.stringify({ goal, facts: FACTS })}`);
		const beside = page.getByRole('region', { name: 'Facts' });
		await expect(beside.getByTestId('fact')).toHaveCount(2);

		// On the goal page: who sets it up, and the card itself, decided there.
		await page.goto(`/local/goal?id=${goal}`);
		await expect(here).toContainText('Your turn: accept the facts.');
		await expect(card.getByText('Proposed by')).toContainText('Repository:');
		await expect(page.getByRole('button', { name: 'Open the setup session' })).toHaveCount(0);
		// Talked through: the page names the repository session as the place, and the same facts come back after it.
		await facts.getByRole('button', { name: 'Talk it through' }).click();
		await expect(facts).toHaveCount(0);
		await expect(page.getByTestId('goal-state')).toHaveText('talking it through');
		await expect(here).toContainText('Your turn: talk it through with the session.');
		await expect(here.getByRole('button', { name: 'Open the repository session' })).toBeVisible();
		await page.goto(terminal);
		await expect(screen(page)).toContainText('answer: talk:');
		await say(page, `tool propose_facts ${JSON.stringify({ goal, facts: FACTS })}`);
		await expect(beside.getByTestId('fact')).toHaveCount(2);
		await page.goto(`/local/goal?id=${goal}`);
		await expect(here).toContainText('Your turn: accept the facts.');
		await facts.getByRole('button', { name: 'Accept all' }).click();
		await facts.getByRole('button', { name: 'Accept facts' }).click();
		await expect(facts).toHaveCount(0);
		await expect(here).toContainText('The session is writing the plan. Nothing for you to do yet.');
		await page.getByRole('tab', { name: /^Decisions/ }).click();
		await expect(page.getByTestId('stage-by')).toContainText('Repository:');

		// Beside the terminal: the answer came back to it, and the plan is decided there.
		await page.goto(terminal);
		await expect(screen(page)).toContainText('answer: accepted');
		await say(page, `tool propose_plan ${JSON.stringify({ goal, markdown: GROUPS })}`);
		const plan = page.getByRole('region', { name: 'Proposed plan' });
		await plan.getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(screen(page)).toContainText('nothing has started');
		const ready = await goalNow(goal);
		expect(ready.progress).toBe('ready');
		expect(ready.sessionId ?? '').toBe('');

		// A second goal ends from its page, and its card goes with it.
		const second = await newGoal('Another file is missing');
		await say(page, `tool propose_facts ${JSON.stringify({ goal: second, facts: FACTS })}`);
		await expect(beside).toBeVisible();
		await page.goto(`/local/goal?id=${second}`);
		await expect(facts).toBeVisible();
		await page.getByRole('button', { name: 'End goal here…' }).click();
		await typeIn(page, page, 'Why it ends here', 'Not needed.');
		await page.getByRole('button', { name: 'End goal here', exact: true }).click();
		await expect(page.getByTestId('goal-state')).toHaveText('ended');
		await expect(page.getByRole('region', { name: 'Facts' })).toHaveCount(0);
		expect((await goalNow(goal)).progress).toBe('ready');
	} finally {
		await api(page, 'TerminalService/CancelSession', { id });
		await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

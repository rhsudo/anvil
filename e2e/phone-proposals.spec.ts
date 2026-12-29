// What a session proposes, decided on a phone, in WebKit, the engine an iPhone uses: an interview, a goal's facts, an
// issue, a plan, a group's plan and a corrected verify, then the password page. The desktop's are goals.spec.ts and
// issues.spec.ts; both layouts share their behaviour (packages/web/src/lib/proposals/).
import { devices, type Page } from '@playwright/test';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, PASSWORD, test } from './anvil.ts';
import { editorText } from './editor.ts';
import { api, decision, groupPlan, repo, say, screen } from './goal.ts';
import { agents, back, ok, onComputer, start, title } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const region = (page: Page, name: string) => page.getByRole('region', { name, exact: true });
const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const sheet = (page: Page, name: string) => page.getByRole('dialog', { name, exact: true });
const open = (page: Page, id: string) => page.goto(`/inbox?proposal=${encodeURIComponent(id)}`);
const decided = (page: Page) => expect(page.getByTestId('proposal-decided')).toBeVisible();

/** Types `line` to the session, on a computer; then waits for `answers` on its screen. */
const tell = (page: Page, id: string, line: string, ...answers: (string | RegExp)[]) =>
	onComputer(page, async () => {
		await page.goto(`/local/terminal?id=${encodeURIComponent(id)}`);
		await expect(screen(page)).toHaveText(/\S/);
		if (line) await say(page, line);
		for (const answer of answers) await expect(screen(page)).toContainText(answer);
	});

/** A goal in setup, its agent the fake CLI. */
async function setUp(page: Page, dir: string) {
	const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Faster reviews', body: 'Reviews of big PRs are slow.' });
	return (await ok(page, 'GoalService/StartSetup', { issueId: issue.id, kind: 'claude' })).sessionId as string;
}

/** The session's facts, accepted as they are. */
async function acceptFacts(page: Page, id: string) {
	await tell(page, id, 'facts', 'proposed, waiting');
	await open(page, id);
	await button(page, 'Accept all').tap();
	await button(page, 'Accept facts').tap();
	await decided(page);
}

async function end(page: Page, dir: string, ...sessions: string[]) {
	for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
	await api(page, 'LocalService/RemoveRepo', { path: dir });
}

/** The marked words, a comment each. */
const highlighted = (page: Page) => page.evaluate(() => [...(CSS.highlights.get('anvil-annotation') ?? [])].map((r) => (r as Range).toString().trim()));

test('an interview is answered and facts are decided', async ({ page }) => {
	test.setTimeout(150_000);
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const id = await setUp(page, dir);
	await tell(page, id, 'interview', 'proposed, waiting');

	// From the Inbox, one question at a time, with the agent's recommendation.
	await page.goto('/inbox');
	await page.getByRole('link', { name: /^Read it: Interview/ }).tap();
	await expect(title(page)).toContainText('Interview');
	const interview = region(page, 'Interview');
	await expect(interview.getByRole('heading', { level: 2 })).toHaveText('Which diffs?');
	await expect(interview).toContainText('Question 1 of 4');
	await expect(interview.getByTestId('recommendation')).toContainText('Big ones only');
	await button(page, 'Use').tap();
	await expect(interview.getByRole('radio', { name: /Big ones only/ })).toBeChecked();
	await expect(interview.getByTestId('recommendation')).toHaveCount(0);
	await button(page, 'Next').tap();

	// An answer of the reader's own, half written: a computer's window shows it too, and so does the phone's again.
	await expect(interview.getByRole('heading', { level: 2 })).toHaveText('Which tab?');
	const own = page.getByLabel('Your own answer');
	await own.fill('The Files');
	await onComputer(page, async () => {
		await expect(interview.getByRole('button', { name: 'Which tab?' })).toHaveAttribute('aria-expanded', 'true');
		await expect(interview.getByLabel('Other')).toHaveValue('The Files');
	});
	await expect(own).toHaveValue('The Files');
	await own.fill('The Files tab');
	await button(page, 'Next').tap();

	// Skipped, with a note; then an option, on the question that says why it is asked.
	await page.getByLabel('Note', { exact: true }).fill('You choose');
	await button(page, 'Skip with note').tap();
	await expect(interview.getByTestId('reason')).toHaveText('Why ask: Only the reader knows who reviews big diffs.');
	await interview.getByRole('radio', { name: /^All/ }).tap();
	await button(page, 'Next').tap();

	// Every answer on one page: a tap goes back to one.
	await expect(interview.getByTestId('answered')).toHaveText('3/4 answered');
	await expect(button(page, 'Which diffs? Big ones only')).toBeVisible();
	await expect(button(page, 'How fast? Skipped · You choose')).toBeVisible();
	await button(page, 'Which tab? The Files tab').tap();
	await own.fill('The Changes tab');
	await button(page, 'All answers').tap();
	await page.getByLabel('Overall note').fill('Keep it small');
	await button(page, 'Send answers').tap();
	await decided(page);
	await tell(page, id, '', 'answer: answered', 'Big ones only', 'The Changes tab', 'Note: You choose', 'Keep it small');

	// The facts: a comment sends them back.
	await tell(page, id, 'facts', 'proposed, waiting');
	await open(page, id);
	const facts = region(page, 'Facts');
	const fact = facts.getByTestId('fact');
	await expect(fact).toHaveCount(2);
	await expect(fact.first().getByTestId('fact-test')).toContainText('e2e/diff.spec.ts');
	await expect(facts.getByTestId('outcome')).toHaveText('2 not decided, 0 commented: sending asks the agent to revise.');
	await button(page, 'Accept fact 1').tap();
	await expect(facts.getByTestId('accepted')).toHaveText('1/2 accepted');
	await button(page, 'Change fact 2').tap();
	await sheet(page, 'Fact 2').getByLabel('Comment').fill('Say where it shows');
	await sheet(page, 'Fact 2').getByRole('button', { name: 'Done' }).tap();
	await expect(fact.nth(1)).toContainText('Say where it shows');
	const again = await decision(page, () => button(page, 'Send for revision').tap());
	await decided(page);
	await tell(page, id, '', 'answer: revise', 'Say where it shows');

	// Again, clean: one is edited and checked by a command, one removed, restored and accepted with the rest.
	await tell(page, id, 'facts', 'proposed, waiting');
	await open(page, id);
	await expect(fact).toHaveCount(2);
	await expect(facts.getByText('Say where it shows')).toHaveCount(0);
	// The first card's answer, sent again, leaves the revised card waiting: it is edited and accepted below.
	await again();
	await button(page, 'Change fact 2').tap();
	await sheet(page, 'Fact 2').getByLabel('The fact').fill('A progress bar shows above the diff.');
	await sheet(page, 'Fact 2').getByRole('switch', { name: 'Auto-verify' }).tap();
	// Closed without Done, it keeps what was typed.
	await sheet(page, 'Fact 2').getByRole('button', { name: 'Close' }).tap();
	await expect(fact.nth(1)).toContainText('A progress bar shows above the diff.');
	await expect(fact.nth(1)).toContainText('auto-verify');
	await button(page, 'Change fact 1').tap();
	await sheet(page, 'Fact 1').getByRole('button', { name: 'Remove' }).tap();
	await expect(fact).toHaveCount(1);
	await expect(facts.getByTestId('removed-fact')).toContainText('A 2,000 line diff scrolls smoothly.');
	await button(page, 'Restore fact 1').tap();
	await expect(fact).toHaveCount(2);
	await button(page, 'Accept all').tap();
	await expect(facts.getByTestId('outcome')).toHaveText('All decided: sending accepts them.');
	await button(page, 'Accept facts').tap();
	await decided(page);
	await tell(page, id, '', 'answer: accepted', 'A progress bar shows above the diff.');
	await end(page, dir, id);
});

const PLAN = `# Plan: faster reviews

Virtualise the [diff](https://example.test/diff).

- Only the visible rows
  - with a margin
- No flicker

| Size | Time |
| --- | --- |
| Big | Slow |

\`\`\`mermaid
graph LR
  a --> b
\`\`\`

\`\`\`sh
just perf
\`\`\`

CHALLENGE: Nothing proves the margin.

## Group 1: Virtual list

Facts: 1
Leaves main working: unused. Nothing reads it yet.

- [ ] Render only the visible rows — verify: \`true\`

## Group 2: Progress

Facts: 2
Leaves main working: complete. It is the last part.

- [ ] Show a progress bar — verify: evidence
`;

test('a plan is commented on by tapping, then approved, approved with comments or sent back', async ({ page }) => {
	test.setTimeout(240_000);
	const dir = repo();
	writeFileSync(join(dir, 'plan.md'), PLAN);
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const body = page.getByTestId('proposal-body');
	const part = sheet(page, 'Comment on this part');
	const comment = part.getByLabel('Comment');
	const save = part.getByRole('button', { name: 'Save comment' });

	// An issue: commented on, Approve says the comment is only advice; approved, it keeps its Save.
	const writer = await start(page, dir, { purpose: 'issue', issueType: 'work', prompt: 'phone-issue' });
	await tell(page, writer, 'propose Sort the notes', 'proposed, waiting');
	await open(page, writer);
	await expect(page.getByTestId('proposal-title')).toHaveText('Sort the notes');
	await expect(button(page, 'Ask for changes')).toBeDisabled();
	await body.getByText('Reviews of big PRs').tap();
	await comment.fill('Which PRs?');
	await save.tap();
	await expect(part).toBeHidden();
	await button(page, 'Approve').tap();
	const ask = sheet(page, 'Approve with 1 comment?');
	await expect(ask).toContainText('Your comment goes along as advice.');
	await ask.getByRole('button', { name: 'Approve with the comment' }).tap();
	const approved = region(page, 'Approved issue');
	await expect(approved.getByTestId('issue-progress')).toHaveText('Approved, not saved yet.');
	await approved.getByRole('button', { name: 'Save' }).tap();
	await expect(approved.getByTestId('issue-progress')).toHaveText('Saved in Anvil.');
	// The agent's feedback reads as the desktop's does.
	await tell(page, writer, '', 'answer: approved with feedback', 'Feedback on: "Reviews of big PRs are slow on the Changes tab."', '> Which PRs?');

	// A goal's plan, with what the council challenged.
	const id = await setUp(page, dir);
	await acceptFacts(page, id);
	await tell(page, id, `plan ${join(dir, 'plan.md')}`, 'Nothing proves the margin.');
	const proposePlan = `tool propose_plan ${JSON.stringify({ markdown: PLAN, resolutions: [{ id: '1', resolution: 'Step 1 does.' }] })}`;
	await tell(page, id, proposePlan);
	await open(page, id);
	await expect(region(page, 'Plan council').getByTestId('challenge')).toContainText('Resolution: Step 1 does.');
	await expect(region(page, 'Parsed groups')).toContainText('2 groups');
	await expect(region(page, 'Parsed groups')).toContainText('2.1 Show a progress bar');

	// Each kind of part takes a comment, quoted as it reads.
	const cell = body.getByRole('cell', { name: 'Slow' });
	const parts: [ReturnType<Page['locator']>, string | RegExp][] = [
		[body.getByRole('heading', { name: 'Plan: faster reviews' }), 'Plan: faster reviews'],
		[body.getByText('Virtualise the'), 'Virtualise the diff.'],
		[body.getByText('Only the visible rows', { exact: false }).first(), 'Only the visible rows'],
		[body.getByText('with a margin'), 'with a margin'],
		[cell, /Size\s+Time\s+Big\s+Slow/],
		[body.getByText('just perf'), 'just perf']
	];
	const marked = ['Plan: faster reviews', 'Virtualise the diff.', 'Only the visible rows', 'with a margin', expect.stringMatching(/^Size\s*Time\s*Big\s*Slow$/), 'just perf'];
	for (const [i, [at, quote]] of parts.entries()) {
		await at.tap({ position: { x: 4, y: 6 } });
		await expect(part.getByTestId('quote')).toHaveText(quote);
		await comment.fill(`Note ${i}`);
		await save.tap();
		await expect(part).toBeHidden();
	}
	await expect.poll(() => highlighted(page)).toEqual(marked);

	// A link is followed and a diagram opens at full size: neither starts a comment.
	const [popup] = await Promise.all([page.waitForEvent('popup'), body.getByRole('link', { name: 'diff' }).tap()]);
	await popup.close();
	await expect(part).toBeHidden();
	await body.getByRole('group', { name: 'Diagram' }).tap();
	const diagram = sheet(page, 'Diagram');
	await expect(diagram.getByRole('group', { name: 'Diagram' })).toBeVisible();
	await diagram.getByRole('button', { name: 'Close' }).tap();
	await expect(diagram).toBeHidden();
	await expect(part).toBeHidden();

	// A tap on a commented part changes its comment, or deletes it.
	await body.getByText('just perf').tap();
	await expect(comment).toHaveValue('Note 5');
	await comment.fill('Not on this machine');
	await save.tap();
	await cell.tap();
	await part.getByRole('button', { name: 'Delete' }).tap();
	await expect.poll(() => highlighted(page)).toEqual(marked.filter((_, i) => i !== 4));
	await expect(region(page, 'Comments').getByRole('button')).toHaveCount(parts.length - 1);

	// Half written, a comment is in a computer's window too, and on the phone again.
	await body.getByText('No flicker').tap();
	await comment.fill('At any');
	await onComputer(page, () => expect.poll(() => editorText(page.getByRole('group', { name: 'New comment' }), 'Comment')).toBe('At any'));
	await expect(comment).toHaveValue('At any');
	await comment.fill('At any speed');
	// Closed without Save, it is kept.
	await part.getByRole('button', { name: 'Close' }).tap();
	await page.getByLabel('Overall comment').fill('Too much at once');
	await button(page, `Ask for changes (${parts.length + 1})`).tap();
	await decided(page);
	await tell(page, id, '', 'Feedback on: "just perf"', '> Not on this machine', 'Feedback on: "No flicker"', '> At any speed');

	// A newer plan starts clean. One pull request in all, and a plain Approve asks nothing.
	await tell(page, id, proposePlan);
	await open(page, id);
	await expect(body).toBeVisible();
	await expect(region(page, 'Comments')).toHaveCount(0);
	const prs = page.getByLabel('Pull requests');
	await expect(page.getByText('Each builds on the one before.')).toBeVisible();
	await prs.selectOption({ label: 'One for the goal' });
	await expect(page.getByText('Nothing merges before the last group.')).toBeVisible();
	await button(page, 'Approve').tap();
	await decided(page);
	await tell(page, id, '', 'the goal is ready');
	const goalId = (await ok(page, 'GoalService/ListGoals', {})).goals.find((g: { cwd: string }) => g.cwd === dir).id as string;
	expect((await ok(page, 'GoalService/GetGoal', { id: goalId })).goal.prs).toBe('GOAL_PRS_WHOLE_GOAL');

	// The same page decides a group's plan, and a step's corrected verify, sent back with one comment on the whole.
	await ok(page, 'GoalService/StartGroup', { goalId, n: 1, kind: 'claude' });
	const steps = groupPlan(1, ['1'], ['- [ ] Render only the visible rows — verify: `true`']);
	await tell(page, id, `tool propose_steps ${JSON.stringify({ markdown: steps })}`);
	await open(page, id);
	await expect(page.getByTestId('proposal-title')).toHaveText('Draft: group 1');
	await button(page, 'Approve').tap();
	await decided(page);
	await tell(page, id, `tool correct_verify ${JSON.stringify({ step: '1.1', verify: 'test -f b.txt', reason: 'It checks nothing.' })}`);
	await open(page, id);
	await expect(body).toContainText('test -f b.txt');
	await page.getByLabel('Overall comment').fill('The file is a.txt.');
	await button(page, 'Ask for changes (1)').tap();
	await decided(page);
	await tell(page, id, '', 'The file is a.txt.');
	await end(page, dir, id, writer);
});

test('signing in and entering the password again before an approval work at phone size', async ({ page, browser, baseURL }) => {
	test.setTimeout(120_000);
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const id = await setUp(page, dir);
	await acceptFacts(page, id);
	await tell(page, id, 'plan plan.md', /plan plan\.md\s*proposed, waiting/);
	await ok(page, 'InboxService/StartThread', { repo: dir, subject: 'Where to', body: 'Hi', tags: [] });

	// A phone Anvil has never seen gets the password page: it fits, and stays clear of the keyboard, upright and on its side.
	const { defaultBrowserType: _, ...iPhone } = devices['iPhone 15'];
	const phone = await browser.newContext({ ...iPhone, baseURL, storageState: { cookies: [], origins: [] } });
	const seen = await phone.newPage();
	const field = seen.getByLabel('Password');
	const signIn = async (password = PASSWORD) => {
		await field.fill(password);
		await button(seen, 'Sign in').tap();
	};
	await seen.goto(`/inbox?proposal=${encodeURIComponent(id)}`);
	await expect(field).toHaveAttribute('type', 'password');
	await expect(field).toHaveAttribute('autocomplete', 'current-password');
	const upright = seen.viewportSize()!;
	for (const size of [upright, { width: upright.height, height: upright.width }]) {
		await seen.setViewportSize(size);
		const at = (await button(seen, 'Sign in').boundingBox())!;
		expect(at.y + at.height).toBeLessThan(size.height * (size.height > size.width ? 0.5 : 0.75));
		for (const what of [field, button(seen, 'Sign in')]) expect((await what.boundingBox())!.height).toBeGreaterThanOrEqual(44);
		// A smaller text makes an iPhone zoom in on the field.
		expect(await field.evaluate((el) => parseFloat(getComputedStyle(el).fontSize))).toBeGreaterThanOrEqual(16);
		expect(await seen.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
	}
	await seen.setViewportSize(upright);
	await signIn('not-it');
	await expect(seen.getByRole('alert')).toHaveText('Wrong password.');
	await signIn();

	// A comment made, one half written, and a reply on its way in a thread: the sign-in ends, and all are back after the next.
	const reply = seen.getByRole('textbox', { name: 'Write a reply' });
	const body = seen.getByTestId('proposal-body');
	const part = sheet(seen, 'Comment on this part');
	const comment = part.getByLabel('Comment');
	await expect(body).toBeVisible();
	await back(seen).tap();
	await seen.getByRole('link', { name: /Where to/ }).tap();
	await reply.fill('Half a reply');
	await back(seen).tap();
	await seen.getByRole('link', { name: /^Read it: Plan/ }).tap();
	await body.getByText('Virtualise the diff.').tap();
	await comment.fill('Which one?');
	await part.getByRole('button', { name: 'Save comment' }).tap();
	await body.getByText('Render only the visible rows').tap();
	await comment.fill('With a mar');
	await ok(seen, 'AccessService/SignOutEverywhere', {});
	await expect(seen).toHaveURL(/\/sign-in\?to=/, { timeout: 30_000 });
	await signIn();
	await expect(comment).toHaveValue('With a mar');
	await part.getByRole('button', { name: 'Close' }).tap();
	await expect(region(seen, 'Comments').getByRole('button')).toHaveText([/Which one\?/, /With a mar/]);
	await expect.poll(() => highlighted(seen)).toEqual(['Virtualise the diff.', 'Render only the visible rows — verify: true']);
	expect(await seen.evaluate(() => JSON.stringify(sessionStorage))).not.toContain('Which one?');

	// Signed in, an approval goes through: no password is asked.
	await button(seen, 'Approve').tap();
	await sheet(seen, 'Approve with 2 comments?').getByRole('button', { name: 'Approve with the comments' }).tap();
	await decided(seen);
	await expect(field).toHaveCount(0);
	await back(seen).tap();
	await seen.getByRole('link', { name: /Where to/ }).tap();
	await expect(reply).toHaveValue('Half a reply');
	await phone.close();
	await end(page, dir, id);
});

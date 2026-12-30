// How merged work held up: what caused a bug, on its page, and the numbers of the work it names, on a goal's page and a
// bug's, and per week on the Overview. Each page is looked at on a computer and on a phone, in WebKit. Its pull requests are Local PRs, merged for real.
import { devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test } from './anvil.ts';
import { api, repo, say, screen } from './goal.ts';
import { agents, fits, ok, onComputer, start } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const region = (page: Page, name: string) => page.getByRole('region', { name, exact: true });
const goalPage = (id: string) => `/local/goal?id=${encodeURIComponent(id)}`;
const issuePage = (id: string) => `/local/issue?id=${encodeURIComponent(id)}`;

/** Types a tool call to the session, on a computer, and waits for its answer. */
const tool = (page: Page, session: string, name: string, args: object, answer: string) =>
	onComputer(page, async () => {
		await page.goto(`/local/terminal?id=${encodeURIComponent(session)}`);
		await expect(screen(page)).toContainText('ready');
		await say(page, `tool ${name} ${JSON.stringify(args)}`);
		await expect(screen(page)).toContainText(answer);
	});

/** A repository of its own, with a session that fixes bugs in it. */
async function setUp(page: Page) {
	const dir = repo();
	const git = (...args: string[]) => execFileSync('git', args, { cwd: dir, encoding: 'utf8' }).trim();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const session = await start(page, dir, { purpose: 'repo' });
	const bug = async (title: string) => (await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title, body: 'It breaks.' })).issue.id as string;
	/** A Local PR that adds `<name>.txt`, approved and merged: its url. */
	const merged = async (name: string) => {
		git('switch', '-q', '-c', name);
		writeFileSync(join(dir, `${name}.txt`), `${name}\n`);
		git('add', '.');
		git('commit', '-qm', `Add ${name}`);
		const headSha = git('rev-parse', 'HEAD');
		git('switch', '-q', 'main');
		const { path, number } = await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: name, base: 'main', title: `Add ${name}`, body: '' });
		const pr = { local: { path }, index: number };
		await ok(page, 'PrService/SubmitReview', { pr, event: 'approve', body: 'Good.', headSha });
		const done = await ok(page, 'PrService/RunPrAction', { pr, kind: 'merge', method: 'squash', headSha });
		expect(done.actions.state).toBe('merged');
		return `local:${path}#${number}`;
	};
	/** A bug fixed by a goal, a one-shot whose group is done by its merged pull request. */
	const goal = async (title: string, name: string) => {
		const issue = await bug(title);
		const shot = await ok(page, 'GoalService/OneShot', { issueId: issue, kind: 'claude', openPr: false });
		const url = await merged(name);
		await tool(page, shot.sessionId, 'group_adopt', { goal: shot.goal.id, n: 1, pr: url }, 'answer:');
		await expect.poll(async () => (await ok(page, 'GoalService/GetGoal', { id: shot.goal.id })).goal.state).toBe('done');
		return { id: shot.goal.id as string, issue, url };
	};
	/** A bug fixed without a goal: the pull request linked to it merged, which closed it. */
	const fixed = async (title: string, name: string) => {
		const [issue, url] = [await bug(title), await merged(name)];
		await ok(page, 'IssueService/LinkIssuePr', { id: issue, url });
		await page.goto(issuePage(issue));
		await expect.poll(async () => (await ok(page, 'IssueService/GetIssue', { id: issue })).issue.state).toBe('closed');
		return { issue, url };
	};
	/** A bug whose cause a session named. */
	const from = async (title: string, cause: object) => {
		const id = await bug(title);
		await tool(page, session, 'bug_cause', { id, ...cause }, 'recorded');
		await expect.poll(async () => (await ok(page, 'IssueService/GetIssue', { id })).cause?.kind).toBeTruthy();
		return id;
	};
	const end = async () => {
		await api(page, 'TerminalService/StopAllTerminals', {});
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	};
	return { dir, git, merged, goal, fixed, from, end };
}

/** Looks at the page on a phone, then on a computer. */
async function onBoth(page: Page, url: string, look: () => Promise<void>) {
	await page.goto(url);
	await look();
	await onComputer(page, async () => {
		await page.goto(url);
		await look();
	});
}

const CHARTS = '/overview?part=charts';
/** Opens the Overview's charts for one repository, so other tests' work isn't in them. */
const chartsOf = (page: Page, dir: string) => page.evaluate((dir) => localStorage.setItem('anvil.overview.repo', dir), dir);

// First in this file: a cause is kept for the whole server, and this one looks at the chart before there is any.
test('the Overview charts merged work and what needed a fix, on a computer and a phone', async ({ page }) => {
	test.setTimeout(300_000);
	const at = await setUp(page);
	const held = region(page, 'Held up after merge');
	const goal = await at.goal('Reviews load slowly', 'fast');
	await at.fixed('The list jumps', 'still');
	await onBoth(page, CHARTS, async () => {
		await expect(held).toContainText("It starts when a bug's cause is first named.");
		await expect(held.getByRole('slider')).toHaveCount(0);
	});

	await at.from('The diff is blank', { pr: goal.url });
	const today = await page.evaluate(() => new Date().toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' }));
	await onBoth(page, CHARTS, async () => {
		// One week, this one: the goal and the bug fixed without one, of which the goal needed a fix.
		await expect(held.getByTestId('bar-band')).toHaveCount(1);
		await expect(held).toContainText(`Bugs' causes are recorded since ${today}`);
		await held.getByRole('slider').press('End');
		await expect(held.getByTestId('chart-words')).toHaveText(/^\w{3} \d{1,2} \(too early to tell\) · Merged 2 · Needed a fix 1$/);
		// Drawn lighter, as well as said.
		await expect(held.locator('rect.opacity-40')).toHaveCount(2);
	});
	await at.end();
});

test('choosing a week lists its work and each line opens it', async ({ page }) => {
	test.setTimeout(300_000);
	const at = await setUp(page);
	const held = region(page, 'Held up after merge');
	const goal = await at.goal('Reviews load slowly', 'fast');
	const fixed = await at.fixed('The list jumps', 'still');
	await at.from('The diff is blank', { pr: goal.url });
	await chartsOf(page, at.dir);
	const lines = held.getByTestId('held-up-work');
	const look = async (choose: () => Promise<void>, open: 'tap' | 'click') => {
		for (const [n, url] of [goalPage(goal.id), issuePage(fixed.issue)].entries()) {
			await page.goto(CHARTS);
			await expect(held.getByRole('slider')).toBeVisible();
			await expect(lines).toHaveCount(0);
			await choose();
			// The goal merged first, and needed a fix: it leads.
			await expect(lines).toHaveText([/^\s*Reviews load slowly\s*Goal · needed a fix\s*$/, /^\s*The list jumps\s*Bug\s*$/]);
			if (open === 'tap' && !n) await fits(page, 'a chosen week');
			await lines.nth(n).getByRole('link')[open]();
			await expect(page).toHaveURL(url);
		}
	};
	await look(() => held.getByRole('slider').tap(), 'tap');
	await onComputer(page, () => look(() => held.getByRole('slider').press('ArrowLeft'), 'click'));
	await at.end();
});

test("a bug's page links what caused it, on a computer and a phone", async ({ page }) => {
	test.setTimeout(300_000);
	const at = await setUp(page);
	const cause = region(page, 'Caused by');
	const goal = await at.goal('Reviews load slowly', 'fast');
	const fixed = await at.fixed('The list jumps', 'still');
	const alone = await at.merged('alone');

	for (const [named, title, sub, href] of [
		[goal.url, 'Reviews load slowly', 'Goal · Local PR #1', goalPage(goal.id)],
		[fixed.url, 'The list jumps', 'Bug · Local PR #2', issuePage(fixed.issue)],
		[alone, 'Local PR #3', 'Pull request', `/local/pr?${new URLSearchParams({ path: alone.slice('local:'.length, -2), n: '3' })}`]
	]) {
		const id = await at.from(`From ${title}`, { pr: named });
		await onBoth(page, issuePage(id), async () => {
			await expect(cause).toContainText(sub);
			await expect(cause.getByRole('link', { name: title })).toHaveAttribute('href', href);
		});
	}
	const sha = at.git('rev-list', '--max-parents=0', 'HEAD');
	await onBoth(page, issuePage(await at.from('From a commit', { commit: sha })), async () => {
		await expect(cause).toContainText(`Commit ${sha.slice(0, 10)}`);
		// Without a forge, one commit has no page.
		await expect(cause.getByRole('link')).toHaveCount(0);
	});
	const none = await at.from('From nowhere', { none: 'It never worked.' });
	await onBoth(page, issuePage(none), () => expect(cause).toContainText('It never worked.'));
	// Nobody named what caused this one.
	await onBoth(page, issuePage(fixed.issue), async () => {
		await expect(region(page, 'Issue')).toBeVisible();
		await expect(cause).toHaveCount(0);
	});

	// The link opens what it names.
	await page.goto(issuePage(await at.from('From the goal again', { pr: goal.url })));
	await fits(page, 'a bug with its cause');
	await cause.getByRole('link').tap();
	await expect(page).toHaveURL(new RegExp(`/local/goal\\?id=${goal.id}`));
	await at.end();
});

/** The section shows these numbers in order, and a line that links each bug, and one for each revert. */
async function shows(page: Page, numbers: string[], bug: { id: string; title: string }, revert: { sha: string; title: string }) {
	const held = region(page, 'Held up after merge');
	const labels = ['Bugs traced to it', 'Reverts', 'Failed CI runs', 'Findings accepted', 'Departures from the plan'];
	for (const [n, label] of labels.entries()) await expect(held.getByText(label, { exact: true }).locator('..')).toHaveText(`${label} ${numbers[n]}`);
	const lines = held.getByTestId('held-up-line');
	await expect(lines).toHaveCount(2);
	await expect(lines.nth(0).getByRole('link', { name: bug.title })).toHaveAttribute('href', issuePage(bug.id));
	await expect(lines.nth(1)).toContainText(revert.title);
	await expect(lines.nth(1)).toContainText(revert.sha.slice(0, 10));
}

test("a merged goal's page shows how it held up as metric tiles, on a computer and a phone", async ({ page }) => {
	test.setTimeout(300_000);
	const at = await setUp(page);
	const goal = await at.goal('Reviews load slowly', 'fast');
	at.git('revert', '--no-edit', 'HEAD');
	const revert = { sha: at.git('rev-parse', 'HEAD'), title: 'Revert "Add fast' };
	const title = 'The diff is blank';
	const bug = { id: await at.from(title, { pr: goal.url }), title };
	await onBoth(page, goalPage(goal.id), () => shows(page, ['1', '1', '0', '0', '0'], bug, revert));
	await page.goto(goalPage(goal.id));
	await expect(region(page, 'Held up after merge')).toBeVisible();
	await fits(page, 'a goal that merged');
	// The bug it fixed shows the same.
	await onBoth(page, issuePage(goal.issue), () => shows(page, ['1', '1', '0', '0', '0'], bug, revert));
	// Folded on the goal's page, it stays folded there and open on the bug's.
	await onComputer(page, async () => {
		const tile = region(page, 'Held up after merge').getByText('Reverts', { exact: true });
		await page.goto(goalPage(goal.id));
		await region(page, 'Held up after merge').locator('summary').click();
		await expect(tile).toBeHidden();
		await page.goto(issuePage(goal.issue));
		await expect(tile).toBeVisible();
		await page.goto(goalPage(goal.id));
		await expect(region(page, 'Held up after merge')).toBeVisible();
		await expect(tile).toBeHidden();
	});
	await at.end();
});

test("a fixed bug's page shows how it held up as metric tiles, on a computer and a phone", async ({ page }) => {
	test.setTimeout(300_000);
	const at = await setUp(page);
	const fixed = await at.fixed('The list jumps', 'still');
	at.git('revert', '--no-edit', 'HEAD');
	const revert = { sha: at.git('rev-parse', 'HEAD'), title: 'Revert "Add still' };
	const title = 'The list is empty';
	const bug = { id: await at.from(title, { pr: fixed.url }), title };
	// It had no goal: nobody counted its CI runs, findings or departures.
	await onBoth(page, issuePage(fixed.issue), () => shows(page, ['1', '1', '–', '–', '–'], bug, revert));
	await page.goto(issuePage(fixed.issue));
	await expect(region(page, 'Held up after merge')).toBeVisible();
	await fits(page, 'a fixed bug');
	// Nothing of this one merged.
	await onBoth(page, issuePage(bug.id), async () => {
		await expect(region(page, 'Caused by')).toBeVisible();
		await expect(region(page, 'Held up after merge')).toHaveCount(0);
	});
	await at.end();
});

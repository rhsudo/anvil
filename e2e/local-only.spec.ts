// Invariant 10's guard (issue ea8ea532, part 7): with no forge, no itsaplan and no model set up (the fake CLI and fake
// pi only), an issue goes from New issue through a one-shot on the Work queue to a Local PR whose own workflow runs
// as local checks, merged locally. A change that quietly needs a remote service fails here.
import { expect, test } from './anvil.ts';
import { toSessionPage } from './dock.ts';
import { api, buildApprovedPlan, fake, finishThroughAnvil, repo, say, screen, sessionId, setCommands } from './goal.ts';
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';

// Local checks need `act` and `docker` on Anvil's PATH: the fakes replay the head's `.fake-act`.
test.use({ serverEnv: { PATH: `${join(import.meta.dirname, '../tests/fake-act')}:${process.env.PATH}` } });

const WORKFLOW = 'on: pull_request\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make\n';
const PASSES = [
	'{"job":"CI/build  ","step":"Run make","msg":"✅  Success - Run make","stepResult":"success"}',
	'{"job":"CI/build  ","msg":"🏁  Job succeeded","jobResult":"success"}'
].join('\n');

test('an issue runs as a one-shot to a Local PR with local checks, merged locally, with nothing set up', async ({ page }) => {
	test.setTimeout(240_000);
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	const agents = (list: object[]) => api(page, 'SettingsService/UpdateSettings', { settings: { agents: { agents: list } } });

	// Nothing is set up.
	await page.goto('/');
	await expect(page.getByTestId('adapter-forgejo')).toContainText('Not set up');
	await expect(page.getByTestId('adapter-itsaplan')).toContainText('Not set up');

	await setCommands(page, fake);
	expect((await agents([{ kind: 'AGENT_KIND_CLAUDE', model: '' }])).ok()).toBe(true);
	const dir = repo();
	const git = (...args: string[]) => execFileSync('git', args, { cwd: dir, encoding: 'utf8' });
	mkdirSync(join(dir, '.github/workflows'), { recursive: true });
	writeFileSync(join(dir, '.github/workflows/ci.yml'), WORKFLOW);
	writeFileSync(join(dir, '.fake-act'), PASSES);
	git('add', '.github', '.fake-act');
	git('commit', '-qm', 'CI');
	const sessions: string[] = [];
	try {
		// Recorded through New issue: saved in Anvil, filed nowhere.
		await page.goto('/local');
		await page.getByRole('button', { name: '+ Repository' }).click();
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		const region = page.getByRole('region', { name: basename(dir), exact: true });
		await expect(region.getByTestId('worktree')).toBeVisible();
		await region.getByRole('button', { name: `New issue in ${basename(dir)}` }).click();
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
		await expect(page).toHaveURL(/\/local\/issue\?id=/);
		const issueId = new URL(page.url()).searchParams.get('id')!;

		// Queued as a one-shot, then started on the Work queue.
		await page.getByRole('button', { name: 'Mark ready for work' }).click();
		await page.getByRole('button', { name: 'Queue as one-shot' }).click();
		await expect(page.getByTestId('queued')).toHaveText('Queued: next in its repository, as a one-shot');
		await page.goto('/work');
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'Start', exact: true }).click();

		// The one-shot's group 1 plans, then builds.
		let goal = '';
		let plan = '';
		await expect
			.poll(
				async () => {
					const goals = ((await (await api(page, 'GoalService/ListGoals', {})).json()).goals ?? []) as { id: string; issueId: string }[];
					goal = goals.find((g) => g.issueId === issueId)?.id ?? '';
					if (!goal) return '';
					plan = (await (await api(page, 'GoalService/GetGoal', { id: goal })).json()).groups?.[0]?.sessionId ?? '';
					return plan;
				},
				{ timeout: 15_000 }
			)
			.not.toBe('');
		sessions.push(plan);
		await page.goto(`/local/terminal?id=${encodeURIComponent(plan)}`);
		sessions.push(await buildApprovedPlan(page, 1, [], ['- [ ] Make made.txt — verify: `test -f made.txt`']));
		await expect(screen(page)).toContainText('Use the group-session skill');
		await say(page, 'make made.txt');
		await say(page, 'commit Add made.txt');
		await expect(screen(page)).toContainText('committed');
		await say(page, 'step 1.1');
		await expect(screen(page)).toContainText('answer: passed');
		await finishThroughAnvil(page);

		// Its Local PR: the repository's own workflow ran as a local check, and passed.
		await page.goto(`/local/goal?id=${encodeURIComponent(goal)}`);
		await page.getByTestId('group').first().getByRole('link', { name: /^Local PR / }).click();
		await page.getByRole('navigation', { name: 'Pull request' }).getByRole('link', { name: /^Checks/ }).click();
		const check = page.getByTestId('checks-list').getByTestId('check-row').filter({ hasText: 'build' });
		await expect(check).toHaveAttribute('data-state', 'passed', { timeout: 30_000 });

		// Ready, approved and merged, all in Anvil.
		await page.getByRole('link', { name: 'Summary' }).click();
		const side = page.getByTestId('pr-sidebar');
		await side.getByRole('button', { name: 'Mark ready for review' }).click();
		await page.getByRole('link', { name: /^Changes/ }).click();
		await page.getByTestId('review-button').click();
		await page.getByRole('radio', { name: /Approve/ }).check();
		await page.getByRole('button', { name: 'Submit review' }).click();
		await expect(page.getByRole('status').filter({ hasText: 'Review posted' })).toBeVisible();
		await page.getByRole('link', { name: 'Summary' }).click();
		await expect(side.getByRole('button', { name: 'Merge', exact: true })).toBeEnabled({ timeout: 15_000 });
		await side.getByRole('button', { name: 'Merge', exact: true }).click();
		await page.getByRole('dialog', { name: /^Merge #/ }).getByRole('button', { name: 'Confirm merge' }).click();
		await expect(page.getByTestId('pr-state')).toHaveText('merged');

		// main has the work, and nothing was ever pushed anywhere.
		expect(git('show', 'main:made.txt')).toBeDefined();
		expect(git('remote').trim()).toBe('');

		await page.goto('/work');
		const since = page.getByRole('region', { name: 'Since you left' }).getByTestId('since-item').filter({ hasText: 'Add the file' });
		// The merge reaches the report through the PR watcher's next look (every 60s), even for a Local PR.
		await expect(since).toContainText('#1 merged', { timeout: 75_000 });
		expect(errors).toEqual([]);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await api(page, 'TerminalService/DismissTerminal', { id });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await agents([]);
		await setCommands(page, '');
	}
});

import { basename } from 'node:path';
import { expect, test } from './anvil.ts';
import { api, buildApprovedPlan, fake, goalOf, repo, say, screen, setCommands, setUpGoal, startGoal } from './goal.ts';

// A review whose model goes silent: the review session's log stops after its (stale) prompt, the goal actor's stall
// tick retries it and types continue, and the stall label shows on the goal page, the review's console tab and its
// session page while the session stays running and silent.

test.use({ serverEnv: { FAKE_CLI_SILENT_REVIEW: '1', FAKE_CLI_STALE_MS: '120000' } });

const ONE_GROUP = `# Plan: one file

## Group 1: The file

Facts: 1, 2

- [ ] Make made.txt — verify: \`test -f made.txt\`
`;

test('a stalled review shows its stall on the goal page, its console tab and its session page', async ({ page }) => {
	test.setTimeout(150_000);
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	await setCommands(page, fake);
	expect(
		(
			await api(page, 'SettingsService/UpdateSettings', {
				settings: { reviewSession: { kind: 'AGENT_KIND_CLAUDE' } }
			})
		).ok()
	).toBe(true);
	const dir = repo(ONE_GROUP);
	const sessions: string[] = [];
	const label = /^review: no output since \d{2}:\d{2}$/;
	try {
		await setUpGoal(page, dir, sessions);
		await startGoal(page, sessions);
		await buildApprovedPlan(page, 1, ['1', '2'], ['- [ ] Make made.txt — verify: `test -f made.txt`']);
		await say(page, 'make made.txt');
		await say(page, 'commit Add made.txt');
		await expect(screen(page)).toContainText('committed');
		await say(page, 'step 1.1');
		await expect(screen(page)).toContainText('answer: passed');

		// A one-minute stall limit (the minimum) so the stale review prompt is detected at once.
		expect(
			(
				await api(page, 'SettingsService/UpdateSettings', {
					settings: { stallLimit: { minutes: 1 } }
				})
			).ok()
		).toBe(true);
		const goal = await goalOf(page);
		await say(page, 'finish Adds made.txt.');

		// The goal page shows the review's stall from the first miss (its group poll is every 5 s).
		await page.goto(`/local/goal?id=${encodeURIComponent(goal)}`);
		const stalled = page.getByTestId('goal-stall');
		await expect(stalled).toHaveText(label, { timeout: 60_000 });
		const shown = (await stalled.textContent())!;

		// The review session's console tab shows the same label in SessionPanels; its Session page link carries the id.
		const opener = page.getByRole('button', { name: 'Open the console' });
		const dock = page.getByTestId('repo-side-panel');
		await expect(opener.or(dock.filter({ visible: true }))).toBeVisible();
		if (await opener.isVisible()) await opener.click();
		const reviewTab = dock.getByRole('tab', { name: /^Review: / });
		await expect(reviewTab).toBeVisible({ timeout: 15_000 });
		await reviewTab.click();
		const pane = dock.getByTestId('console-pane').filter({ visible: true });
		await expect(pane.getByTestId('session-stall')).toHaveText(label);
		await expect(pane.getByTestId('session-stall')).toHaveText(shown);
		await expect(pane).toContainText('running');
		await expect(screen(page)).not.toContainText('ready');
		const href = (await pane.getByRole('link', { name: 'Session page' }).getAttribute('href'))!;
		const review = new URL(href, 'http://x').searchParams.get('id')!;
		expect(review).not.toBe('');
		sessions.push(review);

		// Its own page shows it in the toolbar too, with the session still running and silent.
		await page.goto(href);
		await expect(page.getByTestId('terminal-stall')).toHaveText(label);
		await expect(page.getByTestId('terminal-stall')).toHaveText(shown);
		await expect(page.getByTestId('session-stall')).toHaveText(label);
		await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeVisible();
		await expect(page.getByRole('button', { name: 'Pause', exact: true })).toHaveCount(0);
		await expect(screen(page)).not.toContainText('ready');
		expect(errors).toEqual([]);
	} finally {
		for (const id of [...sessions].reverse()) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

test('a second review waits its turn: the goal page says for what, and Stop ends the wait', async ({ page }) => {
	test.setTimeout(150_000);
	await setCommands(page, fake);
	// The silent reviews are not stalled here.
	const settings = { reviewSession: { kind: 'AGENT_KIND_CLAUDE' }, stallLimit: { minutes: 60 } };
	expect((await api(page, 'SettingsService/UpdateSettings', { settings })).ok()).toBe(true);
	const dirs = [repo(ONE_GROUP), repo(ONE_GROUP)];
	const sessions: string[] = [];
	const goals: { id: string; work: string }[] = [];
	const status = page.getByTestId('finish-status');
	try {
		// Both built before either finishes: the second's plan council would wait behind the first's review.
		for (const dir of dirs) {
			await setUpGoal(page, dir, sessions);
			const work = await startGoal(page, sessions);
			await buildApprovedPlan(page, 1, ['1', '2'], ['- [ ] Make made.txt — verify: `test -f made.txt`']);
			await say(page, 'make made.txt');
			await say(page, 'commit Add made.txt');
			await expect(screen(page)).toContainText('committed');
			await say(page, 'step 1.1');
			await expect(screen(page)).toContainText('answer: passed');
			goals.push({ id: await goalOf(page), work });
		}
		const [first] = goals;
		const waiting = `Waiting: a review in ${basename(dirs[0])} uses this model`;
		for (const { id, work } of goals) {
			await page.goto(`/local/terminal?id=${encodeURIComponent(work)}`);
			await expect(screen(page)).toContainText('answer: passed');
			await say(page, 'finish Adds made.txt.');
			// The panel beside the work session, then the goal page.
			const text = id === first.id ? 'waiting for the review' : waiting;
			await expect(page.getByTestId('finishing')).toContainText(text);
			await page.goto(`/local/goal?id=${encodeURIComponent(id)}`);
			await expect(status).toContainText(text);
		}

		await status.getByRole('button', { name: 'Stop', exact: true }).click();
		await expect(status).toBeHidden();
		// The running one goes on, and the stopped one has left the line.
		await page.goto(`/local/goal?id=${encodeURIComponent(first.id)}`);
		await expect(status).toContainText('waiting for the review');
	} finally {
		for (const id of [...sessions].reverse()) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		for (const path of dirs) await api(page, 'LocalService/RemoveRepo', { path });
		await setCommands(page, '');
	}
});

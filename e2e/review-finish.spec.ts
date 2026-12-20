import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { toSessionPage } from './dock.ts';
import { api, buildApprovedPlan, fake, goalOf, repo, say, screen, sessionId, setCommands, setUpGoal } from './goal.ts';

// Stopping a group's review ends the review session and finish_group's wait together, from the goal page or the review
// console tab; a later finish_group on the unchanged head resumes the stopped conversation (its visible argv keeps the
// old conversation id through --resume). The review holds without recording, so the argv stays on screen.

test.use({ serverEnv: { FAKE_CLI_REVIEW_HOLD: '1' } });

const ONE_GROUP = `# Plan: one file

## Group 1: The file

Facts: 1, 2

- [ ] Make made.txt — verify: \`test -f made.txt\`
`;

/** A goal and group 1 ready with its work committed and step passed; starts finish_group and the held review. */
async function startHeldFinish(page: Page, sessions: string[]) {
	await setCommands(page, fake);
	expect(
		(
			await api(page, 'SettingsService/UpdateSettings', {
				settings: { reviewSession: { kind: 'AGENT_KIND_CLAUDE' } }
			})
		).ok()
	).toBe(true);
	const dir = repo(ONE_GROUP);
	await setUpGoal(page, dir, sessions);
	await page.getByRole('button', { name: 'Start goal with Claude Code' }).click();
	await toSessionPage(page);
	sessions.push(sessionId(page));
	const group = await buildApprovedPlan(page, 1, ['1', '2'], ['- [ ] Make made.txt — verify: `test -f made.txt`']);
	sessions.push(group);
	await expect(screen(page)).toContainText('Use the group-session skill');
	await say(page, 'make made.txt');
	await say(page, 'commit Add made.txt');
	await expect(screen(page)).toContainText('committed');
	await say(page, 'step 1.1');
	await expect(screen(page)).toContainText('answer: passed');
	const goal = await goalOf(page);
	await say(page, 'finish Adds made.txt.');
	return { dir, goal, group };
}

/** On the goal page once its group card shows finish_group running. */
async function goalFinishing(page: Page) {
	await expect(page.getByTestId('group')).toContainText('finish_group', { timeout: 30_000 });
}

/** Opens the console and its review tab; returns the dock, tab and visible pane. */
async function openReviewTab(page: Page) {
	const opener = page.getByRole('button', { name: 'Open the console' });
	const dock = page.getByTestId('repo-side-panel');
	if (await opener.isVisible()) {
		await opener.click();
		if (!(await dock.isVisible().catch(() => false))) {
			await page.waitForTimeout(200);
			if (!(await dock.isVisible().catch(() => false))) await opener.click();
		}
	}
	const tab = dock.getByRole('tab', { name: /^Review: / });
	await expect(tab).toBeVisible({ timeout: 30_000 });
	await tab.click();
	const pane = dock.getByTestId('console-pane').filter({ visible: true });
	return { dock, tab, pane };
}

async function cleanUp(page: Page, sessions: string[], dir: string) {
	for (const id of [...sessions].reverse()) await api(page, 'TerminalService/CancelSession', { id });
	for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
	if (dir) await api(page, 'LocalService/RemoveRepo', { path: dir });
	await setCommands(page, '');
}

test('one Stop from the goal page ends review and wait together, and the next finish_group resumes the conversation', async ({ page }) => {
	test.setTimeout(150_000);
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	const sessions: string[] = [];
	let dir = '';
	try {
		const started = await startHeldFinish(page, sessions);
		dir = started.dir;
		await page.goto(`/local/goal?id=${encodeURIComponent(started.goal)}`);
		await goalFinishing(page);
		const { dock, pane } = await openReviewTab(page);
		const paneScreen = pane.locator('.xterm-rows');
		const href = (await pane.getByRole('link', { name: 'Session page' }).getAttribute('href'))!;
		const oldReview = new URL(href, 'http://x').searchParams.get('id')!;
		expect(oldReview).not.toBe('');
		sessions.push(oldReview);
		await expect(paneScreen).toContainText(`--session-id|${oldReview}`, { timeout: 15_000 });

		// The group card on the goal page shows Stop while its finish/review is active.
		const groupCard = page.getByTestId('group');
		const stop = groupCard.getByRole('button', { name: 'Stop', exact: true });
		await expect(stop).toBeVisible({ timeout: 30_000 });
		await stop.click();
		await expect(stop).toHaveCount(0, { timeout: 15_000 });
		await expect(dock.getByRole('tab', { name: /^Review: / })).toHaveCount(0, { timeout: 15_000 });

		// finish_group's wait ended with the stop and CI state.
		await page.goto(`/local/terminal?id=${encodeURIComponent(started.group)}`);
		await expect(screen(page)).toContainText('review stopped by the reader', { timeout: 15_000 });
		await expect(screen(page)).toContainText('CI at');

		// The next finish_group on the unchanged head resumes the stopped conversation.
		await say(page, 'finish Adds made.txt.');
		await page.goto(`/local/goal?id=${encodeURIComponent(started.goal)}`);
		await goalFinishing(page);
		const resumed = await openReviewTab(page);
		const resumedScreen = resumed.pane.locator('.xterm-rows');
		await expect(resumedScreen).toContainText(`--resume|${oldReview}`, { timeout: 15_000 });
		await expect(resumedScreen).toContainText('Continue the review and call record_review', { timeout: 15_000 });
		const resumedHref = (await resumed.pane.getByRole('link', { name: 'Session page' }).getAttribute('href'))!;
		const newReview = new URL(resumedHref, 'http://x').searchParams.get('id')!;
		expect(newReview).not.toBe(oldReview);
		sessions.push(newReview);
		expect(errors).toEqual([]);
	} finally {
		await cleanUp(page, sessions, dir);
	}
});

test('one Stop from the goal page ends a background review after finish_group returned early', async ({ page }) => {
	test.setTimeout(150_000);
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	const sessions: string[] = [];
	let dir = '';
	try {
		const started = await startHeldFinish(page, sessions);
		dir = started.dir;
		await page.goto(`/local/goal?id=${encodeURIComponent(started.goal)}`);
		await goalFinishing(page);
		const { dock, pane } = await openReviewTab(page);
		const href = (await pane.getByRole('link', { name: 'Session page' }).getAttribute('href'))!;
		const review = new URL(href, 'http://x').searchParams.get('id')!;
		expect(review).not.toBe('');
		sessions.push(review);

		// A tag makes finish_group return early while its review keeps running in the background.
		expect(
			(
				await api(page, 'InboxService/StartThread', {
					repo: dir,
					subject: 'A note for the group session',
					body: 'Read this while the review runs.',
					tags: [started.group]
				})
			).ok()
		).toBe(true);
		const groupCard = page.getByTestId('group');
		await expect(groupCard).toContainText('review running in the background', { timeout: 30_000 });
		const stop = groupCard.getByRole('button', { name: 'Stop', exact: true });
		await expect(stop).toBeVisible();
		await stop.click();
		await expect(stop).toHaveCount(0, { timeout: 15_000 });
		await expect(dock.getByRole('tab', { name: /^Review: / })).toHaveCount(0, { timeout: 15_000 });

		// With no wait active, the stop message with no-CI state goes to the group session's inbox thread.
		await page.goto('/inbox');
		const stopThread = page.getByTestId('inbox-thread').filter({ hasText: 'Review stopped by the reader' });
		await expect(stopThread).toBeVisible({ timeout: 15_000 });
		await stopThread.click();
		const stopped = page.getByTestId('inbox-message').filter({ hasText: 'review stopped by the reader' });
		await expect(stopped).toContainText('CI at');
		await expect(stopped).toContainText(': none');
		expect(errors).toEqual([]);
	} finally {
		await cleanUp(page, sessions, dir);
	}
});

test('one Stop from the review console tab ends review and wait together', async ({ page }) => {
	test.setTimeout(150_000);
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	const sessions: string[] = [];
	let dir = '';
	try {
		const started = await startHeldFinish(page, sessions);
		dir = started.dir;
		await page.goto(`/local/goal?id=${encodeURIComponent(started.goal)}`);
		await goalFinishing(page);
		const first = await openReviewTab(page);
		const href = (await first.pane.getByRole('link', { name: 'Session page' }).getAttribute('href'))!;
		const review = new URL(href, 'http://x').searchParams.get('id')!;
		expect(review).not.toBe('');
		sessions.push(review);
		await expect(first.pane.locator('.xterm-rows')).toContainText(`--session-id|${review}`, { timeout: 15_000 });

		// A review session's own page shows Stop instead of Pause and Cancel.
		await page.goto(`/local/terminal?id=${encodeURIComponent(review)}`);
		await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeVisible();
		await expect(page.getByRole('button', { name: 'Pause', exact: true })).toHaveCount(0);
		await expect(page.getByRole('button', { name: 'Cancel', exact: true })).toHaveCount(0);

		// The review console tab's Stop ends the review and finish_group's wait together.
		await page.goto(`/local/goal?id=${encodeURIComponent(started.goal)}`);
		await goalFinishing(page);
		const { dock, pane } = await openReviewTab(page);
		const stop = pane.getByRole('button', { name: 'Stop', exact: true });
		await expect(stop).toBeVisible();
		await expect(pane.getByRole('button', { name: 'Pause', exact: true })).toHaveCount(0);
		await expect(pane.getByRole('button', { name: 'Cancel', exact: true })).toHaveCount(0);
		await stop.click();
		await expect(dock.getByRole('tab', { name: /^Review: / })).toHaveCount(0, { timeout: 15_000 });

		await page.goto(`/local/terminal?id=${encodeURIComponent(review)}`);
		await expect(page.getByRole('status').filter({ hasText: /^Cancelled/ })).toBeVisible({ timeout: 15_000 });
		await page.goto(`/local/terminal?id=${encodeURIComponent(started.group)}`);
		await expect(screen(page)).toContainText('review stopped by the reader', { timeout: 15_000 });
		await expect(screen(page)).toContainText('CI at');
		expect(errors).toEqual([]);
	} finally {
		await cleanUp(page, sessions, dir);
	}
});

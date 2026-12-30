// A goal's row of phases (its page) and the same words on the board's card and the Overview. The server's states and
// words are tested in crates/core/src/local/phase.rs and crates/server/tests/server/phases.rs; here, that the pages show
// them, follow them live and lead where they say.
import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { basename } from 'node:path';
import { acceptedFacts, api, fake, goalOf, PLAN, repo, say, screen, setCommands, setUpGoal } from './goal.ts';

const phase = (page: Page, name: string) => page.getByTestId('phase').filter({ has: page.getByText(new RegExp(`^\\d ${name}$`)) });

async function cleanUp(page: Page, dir: string, sessions: string[]) {
	expect((await api(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' })).ok()).toBe(true);
	await page.unrouteAll({ behavior: 'ignoreErrors' });
	for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
	for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
	await api(page, 'LocalService/RemoveRepo', { path: dir });
	await setCommands(page, '');
}

test('a goal is followed from its facts to its approval', async ({ page, context }) => {
	test.setTimeout(180_000);
	await setCommands(page, fake);
	const plan = PLAN.replace('## Group 1', 'COUNCIL WAITS\n\n## Group 1');
	const dir = repo(plan);
	const sessions: string[] = [];
	try {
		await acceptedFacts(page, dir, sessions);
		const goal = await goalOf(page);
		// The goal's page stays open in a tab of its own: every change below reaches it without a reload.
		const followed = await context.newPage();
		await followed.goto(`/local/goal?id=${encodeURIComponent(goal)}`);
		const row = followed.getByTestId('phase');
		await expect(row).toHaveCount(9);
		const current = followed.locator('[data-testid="phase"][aria-current="step"]');
		await expect(current).toContainText('The session is writing the plan. Nothing for you to do yet.');
		await expect(phase(followed, 'Facts')).toContainText('2 facts accepted');
		await expect(phase(followed, 'Build')).toContainText('Once you approve the plan');

		// The council reads until the test reports for it: the plan is written, and it isn't the reader's turn.
		await say(page, 'plan plan.md');
		await expect(current).toContainText('The council is reading the plan. Nothing for you to do yet.');
		await expect(current).toHaveAttribute('data-state', 'current');
		const got = await (await api(page, 'GoalService/GetGoal', { id: goal })).json();
		const council = got.goal.phases.find((p: { current?: boolean }) => p.current).sessionId as string;
		sessions.push(council);

		// Hidden, the page asks for nothing; shown again, it follows.
		let reads = 0;
		followed.on('request', (r) => {
			if (r.url().endsWith('GoalService/GetGoal')) reads++;
		});
		const hide = (hidden: boolean) =>
			followed.evaluate((h) => {
				Object.defineProperty(document, 'hidden', { value: h, configurable: true });
				document.dispatchEvent(new Event('visibilitychange'));
			}, hidden);
		await hide(true);
		reads = 0;
		await followed.waitForTimeout(11_000);
		expect(reads).toBe(0);
		await hide(false);
		await expect.poll(() => reads).toBeGreaterThan(0);

		// Its challenge goes to the session: the row goes back to the plan.
		await page.goto(`/local/terminal?id=${encodeURIComponent(council)}`);
		await expect(screen(page)).toContainText('ready');
		await say(page, `tool record_council ${JSON.stringify({ challenges: ['Nothing proves the scroll.'] })}`);
		await expect(current).toContainText("The session is answering the council's 1 challenge.");
		await expect(phase(followed, 'Council')).toContainText('1 challenge, being answered');

		// Answered: the reader's turn, in words, and it leads to the session that has the card.
		await page.goto(`/local/terminal?id=${encodeURIComponent(sessions[1])}`);
		const resolutions = [{ id: '1', resolution: 'Its verify does.' }];
		await say(page, `tool propose_plan ${JSON.stringify({ markdown: plan, resolutions })}`);
		await expect(current).toContainText('Your turn: read and approve the plan.');
		await expect(current).toHaveAttribute('data-state', 'your_turn');
		await expect(phase(followed, 'Council')).toContainText('1 challenge, answered');

		// Too narrow for nine cards, the row scrolls sideways, the page doesn't, and the current card is in view.
		await followed.setViewportSize({ width: 700, height: 800 });
		await followed.reload();
		await expect(current).toBeInViewport({ ratio: 1 });
		expect(await followed.getByTestId('phase-row').evaluate((el) => el.scrollWidth > el.clientWidth && el.scrollLeft > 0)).toBe(true);
		await followed.setViewportSize({ width: 1280, height: 800 });
		await current.getByRole('button').click();
		await expect(followed.getByRole('region', { name: 'Proposed plan' })).toBeVisible();
		await followed.goto(`/local/goal?id=${encodeURIComponent(goal)}`);

		const card = page.getByRole('region', { name: 'Proposed plan' });
		await card.getByRole('button', { name: 'One for the goal' }).click();
		await card.getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(phase(followed, 'Your approval')).toContainText('Approved');
		await expect(current).toContainText("Your turn: it isn't queued. Queue it, or start it now.");
		await expect(phase(followed, 'Build')).toHaveAttribute('aria-current', 'step');
	} finally {
		await cleanUp(page, dir, sessions);
	}
});

test('a board card says what its goal page says, and only the reader’s turn waits on them', async ({ page }) => {
	test.setTimeout(180_000);
	await setCommands(page, fake);
	const dir = repo();
	const sessions: string[] = [];
	try {
		await setUpGoal(page, dir, sessions);
		const goal = new URL(page.url()).searchParams.get('id')!;
		const words = await page.locator('[data-testid="phase"][aria-current="step"]').locator('span').last().textContent();

		// Past its gate and described, CI still running: the next-step card says so too, not "ready for your review".
		await page.route('**/api/anvil.v1.GoalService/GetGoal', async (route) => {
			const response = await route.fetch();
			const json = await response.json();
			json.goal.phases = [{ kind: 'GOAL_PHASE_KIND_CHECKS', state: 'GOAL_PHASE_STATE_CURRENT', name: 'Checks', line: 'Waiting on CI: #298', current: true }];
			for (const g of json.groups) Object.assign(g, { state: 'closed', prUrl: 'http://forge.test/rh/anvil/pulls/298', prOpen: true });
			json.stages.push({ stage: 'final', n: 1, json: JSON.stringify({ passed: 'abc', described: 'abc' }) });
			await route.fulfill({ response, json });
		});
		await page.reload();
		await expect(page.getByTestId('goal-ready')).toHaveText('PR #298 · Waiting on CI: #298');
		await page.goto('/issues');
		// By its repository: the tests' goals share a title.
		const card = page.getByRole('list', { name: new RegExp(basename(dir)) }).getByTestId('board-card');
		const line = card.getByTestId('card-phase');
		await expect(line).toHaveText(words!.trim());

		// Past its gate, as the server says each (crates/server/tests/server/phases.rs).
		const says = async (kind: string, state: string, text: string) => {
			// A read still being answered is let go: it would fail the test.
			await page.unrouteAll({ behavior: 'ignoreErrors' });
			await page.route('**/api/anvil.v1.GoalService/ListGoals', async (route) => {
				const response = await route.fetch();
				const json = await response.json();
				json.goals.find((g: { id: string }) => g.id === goal).phases = [
					{ kind: `GOAL_PHASE_KIND_${kind}`, state: `GOAL_PHASE_STATE_${state}`, name: kind, line: text, current: true, prUrl: 'http://forge.test/rh/anvil/pulls/298' }
				];
				await route.fulfill({ response, json });
			});
		};
		const needs = page.getByRole('region', { name: 'Needs you' });
		for (const [kind, state, text] of [
			['CHECKS', 'CURRENT', 'Waiting on CI: #298'],
			['MERGE', 'CURRENT', 'Passed: your point of contact merges #298'],
			['MERGE', 'YOUR_TURN', 'Your turn: merge #298']
		]) {
			await says(kind, state, text);
			await page.goto('/issues');
			await expect(line.getByRole('link', { name: text })).toHaveAttribute('href', '/pr/rh/anvil/298');
			const reader = state === 'YOUR_TURN';
			await expect(line).toHaveClass(reader ? /text-primary/ : /text-muted-foreground/);
			await page.goto('/overview');
			await expect(needs).not.toContainText('Loading');
			if (reader) await expect(needs).toContainText(text);
			else await expect(needs).not.toContainText('#298');
		}

		// Agents' work: gone in the other modes, though the last word was the reader's turn.
		for (const mode of ['MODE_PAIR', 'MODE_QUIET']) {
			expect((await api(page, 'SettingsService/SetMode', { mode })).ok()).toBe(true);
			await page.goto('/issues');
			await expect(card).toBeVisible();
			await expect(line).toHaveCount(0);
			await page.goto('/overview');
			await expect(needs).toContainText('Nothing waits on you.');
		}
	} finally {
		await cleanUp(page, dir, sessions);
	}
});

// From an issue's card, on the Issues page and the Overview, to the issue and from there to its goal: on a phone, in
// WebKit, the engine an iPhone uses, and in a computer's window.
import { devices, type Page } from '@playwright/test';
import { expect, test } from './anvil.ts';
import { repo, say, screen } from './goal.ts';
import { agents, fits, ok, onComputer } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const card = (page: Page, title: string) => page.getByTestId('board-card').filter({ hasText: title }).getByRole('link', { name: title });
const needs = (page: Page, title: string) => page.getByRole('region', { name: 'Needs you', exact: true }).getByRole('link', { name: title });

test('an issue with a goal opens from its card, and leads to the goal', async ({ page }) => {
	test.setTimeout(120_000);
	const cwd = repo();
	await ok(page, 'LocalService/AddRepo', { path: cwd });
	await agents(page);
	const body = Array.from({ length: 60 }, (_, n) => `Paragraph ${n + 1}.`).join('\n\n');
	const id = (await ok(page, 'IssueService/CreateIssue', { cwd, type: 'work', title: 'Faster reviews', body })).issue.id as string;
	const { goal, sessionId } = await ok(page, 'GoalService/StartSetup', { issueId: id, kind: 'claude' });

	const follow = async (size: string) => {
		for (const [url, link] of [['/issues', card], ['/overview', needs]] as const) {
			await page.goto(url);
			await link(page, 'Faster reviews').click();
			await expect(page, `${size}, from ${url}`).toHaveURL(`/local/issue?id=${id}`);
			await expect(page.getByTestId('issue-body')).toContainText('Paragraph 60.');
			const toGoal = page.getByRole('link', { name: /^Goal: Faster reviews/ });
			await expect(toGoal).toHaveCount(1);
			await expect(toGoal, `${size}: above the text`).toBeInViewport({ ratio: 1 });
			await expect(toGoal).toContainText(words);
			await toGoal.click();
			await expect(page).toHaveURL(`/local/goal?id=${goal.id}`);
		}
	};
	let words = '';
	await onComputer(page, async () => {
		// Its facts wait for the reader, so the Overview has its card.
		await page.goto(`/local/terminal?id=${encodeURIComponent(sessionId)}`);
		await expect(screen(page)).toContainText('ready');
		await say(page, 'facts');
		await expect(screen(page)).toContainText('proposed, waiting');
		words = ((await ok(page, 'GoalService/GetGoal', { id: goal.id })).goal.state as string).replaceAll('_', ' ');
		expect(words).not.toBe('');
		await follow('a computer');
		// Too narrow for the properties beside the text, as with a terminal docked.
		await page.setViewportSize({ width: 760, height: 720 });
		await follow('a narrow window');
	});
	await follow('a phone');
	await page.goto(`/local/issue?id=${id}`);
	await expect(page.getByRole('link', { name: /^Goal: / })).toBeVisible();
	await fits(page, 'an issue with a goal');

	await ok(page, 'TerminalService/CancelSession', { id: sessionId });
	await ok(page, 'LocalService/RemoveRepo', { path: cwd });
});

test("a lane's goal, with no issue of its own, opens from its card", async ({ page }) => {
	const cwd = repo();
	await ok(page, 'LocalService/AddRepo', { path: cwd });
	await agents(page);
	const laneId = (await ok(page, 'IssueService/CreateLane', { cwd, name: 'Polish the notes' })).lane.id as string;
	const { goal, sessionId } = await ok(page, 'GoalService/StartLaneSetup', { laneId, kind: 'claude' });
	const opens = async () => {
		await page.goto('/issues');
		await card(page, 'Polish the notes').click();
		await expect(page).toHaveURL(`/local/goal?id=${goal.id}`);
	};
	await opens();
	await onComputer(page, opens);
	await ok(page, 'TerminalService/CancelSession', { id: sessionId });
	await ok(page, 'LocalService/RemoveRepo', { path: cwd });
});

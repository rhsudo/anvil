import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { choose, combobox } from './combobox.ts';
import { api, repo } from './goal.ts';

// The Overview's briefing across all of Anvil (QueueService.BriefOverview), with the fake pi
// (tests/fake-pi/overview-reply.txt). No Forgejo: there are no PRs. The seeded issue's title carries `slow-reply:1500`
// into the report, so the fake pi pauses between its reply's records (pi gets no server environment) and a run lasts
// long enough to see its live log and to stop it. Tests run in order on one database.

const RUN = { timeout: 30_000 };
const box = (page: Page) => page.getByTestId('briefing-box');
const panel = (page: Page) => box(page).getByTestId('briefing-panel');
const header = (page: Page) => box(page).getByRole('button', { name: /^(Generate|Regenerate|Stop)$/ });

let issueId = '';

/** The Briefing model, and one repository in a project with an urgent issue (BRF-1), the report's first key. */
async function setUp(page: Page) {
	await page.goto('/?section=forgejo');
	await page.getByRole('link', { name: 'Briefings', exact: true }).click();
	await expect(combobox(page, 'Briefing model')).toBeEnabled();
	await choose(page, 'Briefing model', /· local\/fast$/);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');
	const path = repo();
	expect((await api(page, 'LocalService/AddRepo', { path })).ok()).toBe(true);
	const project = await (await api(page, 'IssueService/CreateProject', { name: 'Brief', prefix: 'BRF' })).json();
	expect((await api(page, 'IssueService/LinkProjectRepo', { projectId: project.project.id, path })).ok()).toBe(true);
	const made = await (await api(page, 'IssueService/CreateIssue', { cwd: path, type: 'work', title: 'Fix the parser slow-reply:1500', body: 'x' })).json();
	issueId = made.issue.id;
	expect(made.issue.key).toBe('BRF-1');
	expect((await api(page, 'IssueService/SetIssueLane', { id: issueId, priority: 'urgent', laneId: 0 })).ok()).toBe(true);
}

/** Waits for a run to show its live log, then for its readout. */
async function finish(page: Page) {
	await expect(panel(page).getByTestId('pi-log')).toBeVisible(RUN);
	await expect(box(page).getByTestId('briefing-body')).toBeVisible(RUN);
}

test('with no briefing yet the box is its header, with Generate and no chevron', async ({ page }) => {
	await setUp(page);
	await page.goto('/overview');
	await expect(header(page)).toHaveText('Generate');
	await expect(panel(page)).toHaveCount(0);
	await expect(box(page).getByRole('button', { name: /briefing$/ })).toHaveCount(0);
	await expect(box(page).getByTestId('briefing-age')).toHaveCount(0);
});

test('Generate with no PRs shows the live log with Stop, then the readout with links that open in place', async ({ page }) => {
	await page.goto('/overview');
	await header(page).click();
	await expect(panel(page).getByTestId('pi-log')).toBeVisible(RUN);
	await expect(header(page)).toHaveText('Stop');
	await expect(panel(page).getByTestId('pi-log')).toContainText("Sent Anvil's report to pi");
	const body = box(page).getByTestId('briefing-body');
	await expect(body).toBeVisible(RUN);
	for (const h of ['In short', 'What happened', 'Now', 'Next 24 hours', 'Proposed priorities'])
		await expect(body.getByRole('heading', { name: h, exact: true })).toBeVisible();
	await expect(box(page).getByTestId('briefing-age')).toHaveText(/^24 hours · generated /);
	await expect(header(page)).toHaveText('Regenerate');
	// The agent's URL is text, not a link.
	await expect(body).toContainText('https://example.com/x');
	await expect(body.locator('a[href^="http"]')).toHaveCount(0);
	const pages = page.context().pages().length;
	await body.getByRole('link', { name: 'BRF-1' }).first().click();
	await expect(page).toHaveURL(new RegExp(`/local/issue\\?id=${issueId}$`));
	expect(page.context().pages().length).toBe(pages);
});

test('the window picked is the window run, and stays picked after a reload', async ({ page }) => {
	await page.goto('/overview');
	await expect(combobox(page, 'Briefing window')).toHaveText(/Last 24 hours/);
	await choose(page, 'Briefing window', 'Last 3 days');
	await header(page).click();
	await finish(page);
	await expect(box(page).getByTestId('briefing-age')).toHaveText(/^3 days · generated /);
	await page.reload();
	await expect(combobox(page, 'Briefing window')).toHaveText(/Last 3 days/);
	await expect(box(page).getByTestId('briefing-age')).toHaveText(/^3 days · generated /);
});

test('a briefing older than its window is marked stale', async ({ page }) => {
	await page.goto('/overview');
	await expect(box(page).getByTestId('briefing-age')).toBeVisible();
	await expect(box(page).getByTestId('briefing-stale')).toHaveCount(0);
	await page.clock.install({ time: Date.now() + 4 * 24 * 3_600_000 });
	await page.reload();
	await expect(box(page).getByTestId('briefing-stale')).toHaveText('Stale');
	await expect(box(page).getByTestId('briefing-age')).toHaveText(/generated 4 days ago/);
});

test('the fold is kept across a reload', async ({ page }) => {
	await page.goto('/overview');
	await expect(box(page).getByTestId('briefing-body')).toBeVisible();
	await box(page).getByRole('button', { name: 'Fold briefing' }).click();
	await expect(panel(page)).toHaveCount(0);
	await page.reload();
	await expect(box(page).getByTestId('briefing-age')).toBeVisible();
	await expect(panel(page)).toHaveCount(0);
	await box(page).getByRole('button', { name: 'Open briefing' }).click();
	await expect(box(page).getByTestId('briefing-body')).toBeVisible();
});

test('a stopped run keeps the previous briefing and says why it ended', async ({ page }) => {
	await page.goto('/overview');
	const before = await box(page).getByTestId('briefing-body').innerHTML();
	await header(page).click();
	await expect(panel(page).getByTestId('pi-log')).toBeVisible(RUN);
	await box(page).getByRole('button', { name: 'Stop', exact: true }).click();
	await expect(box(page).getByRole('alert')).toHaveText('Stopped.');
	await expect(header(page)).toHaveText('Regenerate');
	await expect(box(page).getByTestId('briefing-body')).toBeVisible();
	expect(await box(page).getByTestId('briefing-body').innerHTML()).toBe(before);
	await expect(box(page).getByTestId('briefing-age')).toHaveText(/^3 days · generated /);
});

test('the box keeps a third of the window while it runs and after, and its readout scrolls inside', async ({ page }) => {
	await page.setViewportSize({ width: 1280, height: 300 });
	await page.goto('/overview');
	const third = await page.evaluate(() => window.innerHeight / 3);
	const height = async () => (await panel(page).boundingBox())!.height;
	await header(page).click();
	await expect(panel(page).getByTestId('pi-log')).toBeVisible(RUN);
	expect(Math.abs((await height()) - third)).toBeLessThanOrEqual(2);
	await expect(box(page).getByTestId('briefing-body')).toBeVisible(RUN);
	expect(Math.abs((await height()) - third)).toBeLessThanOrEqual(2);
	const body = box(page).getByTestId('briefing-body');
	expect(await body.evaluate((e) => e.scrollHeight > e.clientHeight)).toBe(true);
});

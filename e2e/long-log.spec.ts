// pi's log and chat while a run writes 100,000 characters in small pieces: the text is whole and in order, and the page
// is never busy for longer than 200 ms at a time. pi is the scripted one (tests/fake-pi): `long-reply` in its prompt sets
// how much it thinks aloud, `slow-reply` keeps the run open after that. Local PRs, no forge.
import { execFileSync } from 'node:child_process';
import { renameSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Locator, Page } from '@playwright/test';
import { expect, test } from './anvil.ts';
import { repo } from './goal.ts';
import { observe } from './perf.ts';
import { ok } from './phone.ts';

test.setTimeout(90_000);

const CHARS = 100_000;
const MARKERS = `long-reply:${CHARS} slow-reply:5000`;
const THINKING = Array.from({ length: CHARS / 10 }, (_, i) => String(i).padStart(9, '0')).join(' ');
const model = { model: 'local/fast', thinking: 'low' };

/** A Local PR whose diff (a guide's prompt) and folder's name (a review's) ask the fake pi for the long run; how the
 * services and its page name it. */
async function localPr(page: Page) {
	const made = repo();
	const path = `${made}-${MARKERS.replace(' ', '-')}`;
	renameSync(made, path);
	const git = (...args: string[]) => execFileSync('git', args, { cwd: path });
	git('checkout', '-q', '-b', 'feature');
	writeFileSync(join(path, 'a.txt'), `a // ${MARKERS}\n`);
	git('commit', '-qam', 'feature');
	git('checkout', '-q', 'main');
	await ok(page, 'LocalService/CreateLocalPr', { path, head: 'feature', base: 'main', title: 'Retry uploads', body: '' });
	const url = (tab: string) => `/local/pr?${new URLSearchParams({ path, n: '1', tab })}`;
	return { pr: { owner: '', repo: '', index: 1, local: { path, mode: '', base: '' } }, url };
}

const thinking = (log: Locator) => log.locator('p.italic');

/** The thinking is all there, in order, and no task since the page's load was longer than 200 ms. A page that
 * hangs shows no text in time. */
async function whole(page: Page, p: Locator) {
	const text = async () => (await p.textContent({ timeout: 1000 }).catch(() => ''))?.trim() === THINKING;
	await expect.poll(text, { message: 'the whole text, in order', timeout: 30_000 }).toBe(true);
	await neverBlocked(page);
}

async function neverBlocked(page: Page) {
	const longest = await page.evaluate(() => Math.max(0, ...(window as unknown as { __perf: { tasks: { ms: number }[] } }).__perf.tasks.map((t) => t.ms)));
	expect(longest, 'the longest task, ms').toBeLessThanOrEqual(200);
}

const fromEnd = (log: Locator) => log.evaluate((e) => e.scrollHeight - e.scrollTop - e.clientHeight);

test("a guide's page opened mid-run catches up without blocking, then shows the rest", async ({ page }) => {
	const { pr, url } = await localPr(page);
	await ok(page, 'GuideService/Generate', { pr, options: { style: 'concise', ...model } });
	// The thinking is out by now; the answer comes 10 s after it.
	await page.waitForTimeout(4000);
	await observe(page);
	await page.goto(url('guide'));
	const log = page.getByTestId('pi-log');
	await whole(page, thinking(log));
	await expect.poll(() => fromEnd(log)).toBeLessThan(2);
	await expect(log).toContainText('I read the diff once and grouped it.', { timeout: 20_000 });
	await neverBlocked(page);
	await ok(page, 'GuideService/Cancel', { pr });
});

test("a guide's page open from the start never blocks, follows the end, and stays put once scrolled up", async ({ page }) => {
	const { pr, url } = await localPr(page);
	await observe(page);
	await page.goto(url('guide'));
	await expect(page.getByRole('form', { name: 'Guide setup' })).toBeVisible();
	await ok(page, 'GuideService/Generate', { pr, options: { style: 'concise', ...model } });
	const log = page.getByTestId('pi-log');
	await whole(page, thinking(log));
	await expect.poll(() => fromEnd(log)).toBeLessThan(2);
	await log.evaluate((e) => (e.scrollTop = 300));
	await expect(log).toContainText('I read the diff once and grouped it.', { timeout: 20_000 });
	expect(await log.evaluate((e) => e.scrollTop)).toBe(300);
	await neverBlocked(page);
	await ok(page, 'GuideService/Cancel', { pr });
});

test("an AI review's chat opened mid-run catches up without blocking", async ({ page }) => {
	const { pr, url } = await localPr(page);
	await ok(page, 'AiReviewService/StartAiReview', { pr, options: { ...model, prompt: 'standard' } });
	await page.waitForTimeout(4000);
	await observe(page);
	await page.goto(url('review'));
	await whole(page, page.getByTestId('thinking'));
	await ok(page, 'AiReviewService/CancelAiReview', { pr });
});

test("an AI review's chat open from the start never blocks", async ({ page }) => {
	const { pr, url } = await localPr(page);
	await observe(page);
	await page.goto(url('review'));
	await expect(page.getByRole('form', { name: 'AI review setup' })).toBeVisible();
	// Slowed: at full speed the text laid out again for each piece stays just under the limit on most runs.
	await (await page.context().newCDPSession(page)).send('Emulation.setCPUThrottlingRate', { rate: 3 });
	await ok(page, 'AiReviewService/StartAiReview', { pr, options: { ...model, prompt: 'standard' } });
	await whole(page, page.getByTestId('thinking'));
	await ok(page, 'AiReviewService/CancelAiReview', { pr });
});

test('the Overview opened while its report is written catches up without blocking', async ({ page }) => {
	const cwd = repo();
	await ok(page, 'LocalService/AddRepo', { path: cwd });
	await ok(page, 'SettingsService/UpdateSettings', { settings: { briefings: model } });
	await ok(page, 'IssueService/CreateIssue', { cwd, type: 'work', title: `Fix the parser ${MARKERS}`, body: 'x' });
	await ok(page, 'QueueService/BriefOverview', { window: 'BRIEFING_WINDOW_DAY' });
	await page.waitForTimeout(4000);
	await observe(page);
	await page.goto('/overview');
	const log = page.getByTestId('briefing-panel').getByTestId('pi-log');
	await whole(page, thinking(log));
	await expect.poll(() => fromEnd(log)).toBeLessThan(2);
	await ok(page, 'QueueService/CancelOverviewBriefing', {});
});

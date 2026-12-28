// The guide and the AI review of a pull request on a phone, in WebKit, on Local PRs with no forge: pi is the scripted one
// (tests/fake-pi), which `slow-reply` in its prompt slows, so a run can be watched and stopped.
import { devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, renameSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { expect, test } from './anvil.ts';
import { repo } from './goal.ts';
import { back, fits, ok } from './phone.ts';

test.use({ ...devices['iPhone 15'] });
test.setTimeout(120_000);

const tab = (page: Page, name: string) => page.getByRole('navigation', { name: 'Pull request' }).getByRole('link', { name: new RegExp(`^\\s*${name}\\b`) });

/** A Local PR that changes these files from the first text to the second; its address. `suffix` ends the repository folder's name. */
async function localPr(page: Page, files: Record<string, [string, string]>, suffix = '') {
	const made = repo();
	const dir = made + suffix;
	if (suffix) renameSync(made, dir);
	const git = (...args: string[]) => execFileSync('git', args, { cwd: dir });
	const put = (side: 0 | 1) => {
		for (const [path, texts] of Object.entries(files)) {
			mkdirSync(dirname(join(dir, path)), { recursive: true });
			writeFileSync(join(dir, path), texts[side]);
		}
		git('add', '.');
		git('commit', '-qm', side ? 'feature' : 'base');
	};
	put(0);
	git('checkout', '-q', '-b', 'feature');
	put(1);
	git('checkout', '-q', 'main');
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Retry uploads', body: '' });
	return `/local/pr?${new URLSearchParams({ path: dir, n: '1' })}`;
}

async function quietHasNeither(page: Page) {
	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' });
	try {
		await expect(tab(page, 'Guide')).toHaveCount(0);
		await expect(tab(page, 'Review')).toHaveCount(0);
		await expect(page.getByTestId('summary')).toBeVisible();
	} finally {
		await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	}
}

test('a guide is set up, stopped, written and read, and its files open in the diff', async ({ page }) => {
	const url = await localPr(page, {
		'src/retry.ts': ['export function attempts() {\n\treturn 3;\n}\n', 'export function attempts() {\n\twait(); // slow-reply:2000\n\treturn 3;\n}\n'],
		'src/fmt.ts': ['export const sum = (a: number, b: number) => a+b;\n', 'export const sum = (a: number, b: number) => a + b;\n']
	});
	await page.goto(url);
	await tab(page, 'Guide').tap();
	const guide = page.getByTestId('guide');
	const setup = page.getByRole('form', { name: 'Guide setup' });

	// Every option the desktop has. What is typed is still there after a look at another tab.
	await setup.getByLabel('Style').selectOption('custom');
	await setup.getByLabel('Custom instructions').fill('Start with the retries.');
	await setup.getByLabel('Leave out extensions').fill('.snap');
	await setup.getByLabel('Model').selectOption('local/fast');
	await expect(setup.getByLabel('Thinking')).toBeEnabled();
	await expect(setup.getByRole('switch')).toHaveCount(4);
	const pictures = setup.getByRole('switch', { name: 'Draw pictures' });
	await expect(pictures).not.toBeChecked();
	await pictures.tap();
	await fits(page, "the guide's setup");
	await tab(page, 'Summary').tap();
	await tab(page, 'Guide').tap();
	await expect(setup.getByLabel('Custom instructions')).toHaveValue('Start with the retries.');

	// Watched, and stopped.
	const asked = page.waitForRequest('**/anvil.v1.GuideService/Generate');
	await setup.getByRole('button', { name: 'Generate' }).tap();
	expect((await asked).postDataJSON().options).toMatchObject({ style: 'custom', customInstructions: 'Start with the retries.', hiddenExtensions: ['.snap'], model: 'local/fast', drawPictures: true });
	await expect(guide.getByRole('status')).toContainText(/Writing the guide with .*0:0\d/);
	await expect(page.getByTestId('pi-log')).toContainText('Sent the pull request to pi');
	await fits(page, 'the guide being written');
	await guide.getByRole('button', { name: 'Cancel' }).tap();
	await expect(setup).toBeVisible();

	// Written: its sections, and what was left out.
	await setup.getByRole('button', { name: 'Generate' }).tap();
	await expect(guide.getByRole('heading', { name: 'Retry uploads three times' })).toBeVisible({ timeout: 30_000 });
	const sections = guide.getByRole('list', { name: 'Sections' });
	await expect(sections.getByRole('link')).toHaveText([/1\. Retry count\s*Not reviewed yet · 1 file/, /2\. Housekeeping\s*Not reviewed yet · 1 file/]);
	await guide.getByText('What pi did').tap();
	await expect(page.getByTestId('pi-log')).toContainText('I read the diff once and grouped it.');
	await guide.getByText('1 hunk left out of the prompt as noise').tap();
	await fits(page, 'the guide');

	// One section, with its picture once it is drawn; the code behind it opens in the diff, and Back returns here.
	await sections.getByRole('link', { name: /Retry count/ }).tap();
	const section = page.getByTestId('guide-section');
	await expect(section.locator('.anvil-markdown strong')).toHaveText('three');
	const picture = section.getByTestId('illustration');
	await expect(picture.getByRole('button', { name: 'Play illustration' })).toBeEnabled({ timeout: 60_000 });
	await picture.getByRole('button', { name: 'Next illustration step' }).tap();
	await expect(picture.getByText('Third try', { exact: true })).toBeVisible();
	await picture.getByRole('button', { name: 'Previous illustration step' }).tap();
	await fits(page, 'a section with its picture');
	await picture.getByRole('button', { name: 'Show supporting code' }).tap();
	await expect(page.getByTestId('open-file')).toContainText('retry.ts');
	await expect(page.locator('[data-line][data-here]').first()).toBeAttached();
	await back(page).tap();
	await expect(section.getByRole('heading', { name: 'Retry count' })).toBeVisible();

	// A file opens in the diff, and Back returns to the section where it was.
	const file = section.getByRole('link', { name: /src\/retry\.ts/ });
	await file.scrollIntoViewIfNeeded();
	const top = await section.evaluate((el) => el.scrollTop);
	await file.tap();
	await expect(page.getByTestId('open-file')).toContainText('retry.ts');
	await expect(page.locator('[data-line]').first()).toBeAttached();
	await back(page).tap();
	await expect.poll(() => section.evaluate((el) => el.scrollTop)).toBe(top);

	// Reviewed goes to the next section, and after the last to the guide. It is kept.
	await page.getByRole('button', { name: 'Reviewed, next section' }).tap();
	await expect(section.getByRole('heading', { name: 'Housekeeping' })).toBeVisible();
	await page.getByRole('button', { name: 'Reviewed, back to the guide' }).tap();
	await expect(guide).toContainText('2/2 reviewed');
	await sections.getByRole('link', { name: /Housekeeping/ }).tap();
	await page.getByRole('button', { name: 'Not reviewed' }).tap();
	await back(page).tap();
	await expect(guide).toContainText('1/2 reviewed');
	await page.reload();
	await expect(guide).toContainText('1/2 reviewed');

	// Written again, from the options used last.
	await guide.getByRole('button', { name: 'Regenerate' }).tap();
	await expect(setup.getByLabel('Custom instructions')).toHaveValue('Start with the retries.');
	await setup.getByRole('switch', { name: 'Draw pictures' }).tap();
	await setup.getByRole('button', { name: 'Generate' }).tap();
	await expect(guide.getByRole('status')).toContainText('Writing the guide');
	await expect(guide).toContainText('0/2 reviewed', { timeout: 30_000 });
	await quietHasNeither(page);
});

test('an AI review is watched, stopped and read, and a finding opens at its line', async ({ page }) => {
	// WebKit lets a page copy only within the tap: this one records when it was asked, and what it was given.
	await page.addInitScript(() => {
		const w = window as unknown as { copied?: string; asked?: boolean };
		class Item {
			constructor(readonly given: Record<string, Promise<Blob>>) {}
		}
		Object.defineProperty(window, 'ClipboardItem', { value: Item });
		Object.defineProperty(navigator, 'clipboard', {
			value: {
				write: async ([item]: Item[]) => {
					w.asked = true;
					w.copied = await (await item.given['text/plain']).text();
				}
			}
		});
	});
	// A review's prompt names the pull request, by its repository's folder, and not its diff.
	const url = await localPr(page, { 'a.txt': ['a1\n', 'a2\n'], 'b.txt': ['b1\nb2\nb3\n', 'B1\nB2\nB3\n'] }, '-slow-reply:2000');
	await page.goto(url);
	await tab(page, 'Review').tap();
	const review = page.getByTestId('ai-review');
	const setup = page.getByRole('form', { name: 'AI review setup' });
	await setup.getByLabel('Model').selectOption('local/fast');
	await expect(setup.getByLabel('Thinking')).toBeEnabled();
	await setup.getByLabel('Prompt').selectOption('deep');
	await fits(page, "the AI review's setup");

	// Watched, and stopped.
	const asked = page.waitForRequest('**/anvil.v1.AiReviewService/StartAiReview');
	await setup.getByRole('button', { name: 'Run review' }).tap();
	expect((await asked).postDataJSON().options).toMatchObject({ model: 'local/fast', prompt: 'deep' });
	await expect(review.getByText(/Reviewing with .*0:0\d/)).toBeVisible();
	await expect(review.getByTestId('turn').first()).toBeVisible();
	await fits(page, 'the AI review running');
	await review.getByRole('button', { name: 'Cancel' }).tap();
	await expect(setup).toBeVisible();

	// Read: its verdict, then its findings by severity.
	await setup.getByRole('button', { name: 'Run review' }).tap();
	await expect(review.getByTestId('verdict')).toHaveText('Issues Found', { timeout: 30_000 });
	await expect(review.getByRole('heading', { level: 3 })).toHaveText(['Important 1', 'Nit 3', 'Pre-existing 1']);
	const important = review.getByRole('region', { name: 'Important' }).getByTestId('finding');
	await expect(important).toContainText('a.txt loses its first value.');
	await expect(important).toContainText('Fix: keep a1 in a.txt.');
	await expect(review.getByTestId('unplaced-finding')).toHaveCount(3);
	await fits(page, "the AI review's findings");

	// A finding opens at its line, where it is edited; Back returns to the findings where they were.
	const nit = review.getByTestId('finding').filter({ hasText: "b.txt's block reads oddly." });
	await nit.scrollIntoViewIfNeeded();
	const top = await review.evaluate((el) => el.scrollTop);
	await nit.tap();
	await expect(page.getByTestId('open-file')).toContainText('b.txt');
	await expect(page.locator('[data-line][data-here]').first()).toBeAttached();
	const unsent = page.getByTestId('unsent');
	await expect(unsent).toContainText('nit · AI review · Lines 1–3');
	await unsent.getByRole('button', { name: 'Edit' }).tap();
	const sheet = page.getByRole('dialog');
	await sheet.getByRole('textbox').fill('The block reads oddly to me too.');
	await sheet.getByRole('button', { name: 'Save' }).tap();
	await expect(unsent).toContainText('The block reads oddly to me too.');
	await back(page).tap();
	await expect.poll(() => review.evaluate((el) => el.scrollTop)).toBe(top);
	await expect(review.getByTestId('finding').filter({ hasText: 'to me too' })).toContainText('Edited');

	// Or deleted there.
	await important.tap();
	await expect(page.getByTestId('open-file')).toContainText('a.txt');
	await unsent.getByRole('button', { name: 'Delete' }).tap();
	await expect(unsent).toHaveCount(0);
	await back(page).tap();
	await expect(review.getByRole('heading', { level: 3 })).toHaveText(['Nit 3', 'Pre-existing 1']);

	// The copy is asked for within the tap, before the server has answered.
	let answer = () => {};
	const held = new Promise<void>((resolve) => (answer = resolve));
	await page.route('**/anvil.v1.AiReviewService/GetReviewMarkdown', async (route) => {
		await held;
		await route.continue();
	});
	await review.getByRole('button', { name: 'Copy as Markdown' }).tap();
	await expect.poll(() => page.evaluate(() => (window as unknown as { asked?: boolean }).asked)).toBe(true);
	answer();
	await expect(review.getByText('Copied as Markdown.')).toBeVisible();
	expect(await page.evaluate(() => (window as unknown as { copied?: string }).copied)).toContain('[nit] The block reads oddly to me too.');

	await review.getByRole('button', { name: 'Run again' }).tap();
	await expect(page.getByRole('dialog', { name: 'Run the review again' }).getByLabel('Prompt')).toHaveValue('deep');
	await fits(page, 'running the review again');
	await page.keyboard.press('Escape');
	await quietHasNeither(page);
});

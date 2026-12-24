import { choose, combobox } from './combobox.ts';
import { expect, test } from './anvil.ts';
import type { Locator, Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

// The Guide tab: a PR of two files, a guide written by the fake pi (tests/fake-pi/guide-reply.txt).
const TOKEN = 'e2e-guide-token-3b7e';
let forgejo: Server;
let base = '';
/** The PR's description; "exit 1" in a prompt makes the fake pi fail. */
let description = 'Uploads retry.';

const texts: Record<string, [string, string]> = {
	'src/retry.ts': ['export function attempts() {\n\twait();\n\treturn 3;\n}\n', 'export function attempts() {\n\treturn 3;\n}\n'],
	'src/fmt.ts': ['export const sum = (a: number, b: number) => a + b;\n', 'export const sum = (a: number, b: number) => a+b;\n']
};
/** One hunk: the lines both sides share at the start and end as context, the rest removed and added. */
function hunk(before: string[], after: string[]) {
	let start = 0;
	while (start < before.length && before[start] === after[start]) start++;
	let end = 0;
	while (end < before.length - start && end < after.length - start && before[before.length - 1 - end] === after[after.length - 1 - end]) end++;
	return [
		`@@ -1,${before.length} +1,${after.length} @@`,
		...before.slice(0, start).map((l) => ` ${l}`),
		...before.slice(start, before.length - end).map((l) => `-${l}`),
		...after.slice(start, after.length - end).map((l) => `+${l}`),
		...before.slice(before.length - end).map((l) => ` ${l}`)
	];
}
const diff = Object.entries(texts)
	.map(([path, [after, before]]) =>
		[
			`diff --git a/${path} b/${path}`,
			'index 1111111..2222222 100644',
			`--- a/${path}`,
			`+++ b/${path}`,
			// One changed line, with the file's other lines as context.
			...hunk(before.trimEnd().split('\n'), after.trimEnd().split('\n'))
		].join('\n')
	)
	.join('\n')
	.concat('\n');

const pr = () => {
	const repository = { full_name: 'team/guide', name: 'guide', owner: { login: 'team' } };
	return {
		number: 1,
		html_url: `${base}/team/guide/pulls/1`,
		title: 'Retry uploads',
		body: description,
		user: { login: 'ana' },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: new Date(Date.now() - 86_400_000).toISOString(),
		updated_at: new Date(Date.now() - 3_600_000).toISOString(),
		labels: [],
		requested_reviewers: [{ login: 'me' }],
		comments: 0,
		review_comments: 0,
		additions: 2,
		deletions: 1,
		merge_base: 'mb',
		base: { ref: 'main', sha: 'mb', repo: repository },
		head: { ref: 'retry', sha: 'head1', repo: repository }
	};
};

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const [path, query = ''] = (req.url ?? '').split('?');
		const json = (body: unknown, count?: number) => {
			res.setHeader('content-type', 'application/json');
			if (count !== undefined) res.setHeader('x-total-count', String(count));
			res.end(JSON.stringify(body));
		};
		if (req.headers.authorization !== `token ${TOKEN}` && path !== '/api/v1/version') {
			res.statusCode = 401;
			return json({ message: 'user does not exist' });
		}
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') return json([], 0);
		if (path === '/api/v1/repos/team/guide/pulls/1') return json(pr());
		if (path === '/api/v1/repos/team/guide/pulls/1.diff') return res.end(diff);
		const raw = decodeURIComponent(path).match(/^\/api\/v1\/repos\/team\/guide\/raw\/(.+)$/);
		if (raw && texts[raw[1]]) return res.end(texts[raw[1]][new URLSearchParams(query).get('ref') === 'head1' ? 0 : 1]);
		if (/\/(reviews|comments)$/.test(path)) return json([], 0);
		if (path.endsWith('/status')) return json({ statuses: [] });
		res.statusCode = 404;
		json({ message: 'not found' });
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});

test.afterAll(() => forgejo.close());

async function signIn(page: Page) {
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(base);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
}

/** The guide's on/off pills hide their checkbox under the drawn ring, so the reader (and the test) clicks the pill. */
async function pill(box: Locator, on: boolean) {
	if ((await box.isChecked()) !== on) await box.locator('xpath=ancestor::label[1]').click();
	await expect(box).toBeChecked({ checked: on });
}

test('a guide is generated, its sections show their diffs, pi\'s work reads as a log, and a reviewed section folds and stays reviewed', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/guide/1?tab=guide');
	const setup = page.getByRole('form', { name: 'Guide setup' });
	await expect(combobox(page, 'Model')).toBeEnabled();
	await choose(page, 'Model', /^Fast/);
	// Pictures are off by default.
	await expect(setup.getByLabel('Draw pictures')).not.toBeChecked();
	await pill(setup.getByLabel('Draw pictures'), true);
	await setup.getByRole('button', { name: 'Generate' }).click();

	const guide = page.getByTestId('guide');
	await expect(guide.getByRole('heading', { name: 'Retry uploads three times' })).toBeVisible({ timeout: 15_000 });
	await expect(guide.getByTestId('guide-section').locator('h3')).toHaveText(['Retry count', 'Housekeeping']);
	const first = guide.getByTestId('guide-section').first();
	// The section's own prose: its picture, drawn meanwhile, has strong frame titles too.
	await expect(first.locator('.anvil-markdown strong')).toHaveText('three');
	await expect(first.getByLabel('src/retry.ts', { exact: true })).toBeVisible();
	// The respaced file was left out of the prompt as noise, and still has its section and diff.
	await expect(guide.getByText('1 hunk left out of the prompt as noise')).toBeVisible();

	// The section with a planned picture gets one after the guide (tests/fake-pi/picture-reply.txt): it steps through its
	// frames, and its evidence opens the line in the section's diff.
	const picture = first.getByTestId('illustration');
	await expect(picture.getByText('Retry calls the upload up to three times.')).toBeVisible({ timeout: 15_000 });
	await expect(picture.getByRole('button', { name: 'Play illustration' })).toBeEnabled();
	await expect(picture.getByText('First try', { exact: true })).toBeVisible();
	await picture.getByRole('button', { name: 'Next illustration step' }).click();
	await expect(picture.getByText('Third try', { exact: true })).toBeVisible();
	await picture.getByRole('button', { name: 'Previous illustration step' }).click();
	await picture.getByRole('button', { name: 'Show supporting code' }).click();
	await expect(first.getByLabel('src/retry.ts', { exact: true }).locator('[data-line][data-here]').first()).toBeAttached();
	await expect(guide.getByTestId('guide-section').nth(1).getByTestId('illustration')).toHaveCount(0);

	// The diff's layout controls are on the guide too.
	await expect(guide.getByRole('group', { name: 'Layout' }).getByRole('button', { name: 'Wrap' })).toBeVisible();

	// A symbol in the file's outline jumps to its lines and marks them, as on Changes.
	const retry = first.getByLabel('src/retry.ts', { exact: true });
	await retry.getByRole('button', { name: 'attempts', exact: true }).click();
	await expect(retry.locator('[data-line][data-here]').first()).toBeAttached();
	// The caret folds the file's diff to its header here (nothing recorded), and opens it again.
	await retry.getByRole('button', { name: 'Fold src/retry.ts' }).click();
	await expect(retry.locator('[data-line]')).toHaveCount(0);
	await retry.getByRole('button', { name: 'Open src/retry.ts' }).click();
	await expect(retry.locator('[data-line]').first()).toBeAttached();

	// What pi did: its saved session as a log (the prompt as one line, then its answer).
	await guide.getByText('What pi did').click();
	await expect(guide.getByTestId('pi-log')).toContainText('Sent the pull request to pi');
	await expect(guide.getByTestId('pi-log')).toContainText('I read the diff once and grouped it.');

	await pill(first.getByLabel('Reviewed'), true);
	await expect(guide.getByText('1/2 reviewed')).toBeVisible();
	// A reviewed section folds to one row.
	await expect(first.locator('h3')).toHaveCount(0);
	await expect(first).toContainText('Retry count');
	// Saved before the reload.
	await expect(first.getByLabel('Reviewed')).toHaveAttribute('aria-busy', 'false');
	await page.reload();
	await expect(page.getByTestId('guide').getByText('1/2 reviewed')).toBeVisible();
	await expect(page.getByTestId('guide-section').first().getByLabel('Reviewed')).toBeChecked();
});

// explainer (donor browser check): the picture runs sandboxed, without allow-same-origin, and cannot reach the network;
// typography: the page loads nothing from another origin; explanation-tab: a failed guide says so and can be written
// again; explanation-options: the setup keeps the last options and starts nothing. Left out: reduced motion (the player's timing runs inside the sandbox; covered by ui illustration tests).
test('the picture is sandboxed, nothing loads from elsewhere, and a failed guide can be written again', async ({ page, baseURL }) => {
	const outside: string[] = [];
	page.on('request', (r) => {
		const url = r.url();
		if (!url.startsWith(baseURL ?? '') && !/^(data|blob|about):/.test(url)) outside.push(url);
	});
	await signIn(page);
	await page.goto('/pr/team/guide/1?tab=guide');
	// Alone, it writes its own guide; after the test above, it unfolds the section that one left reviewed.
	const setup = page.getByRole('form', { name: 'Guide setup' });
	await expect(setup.or(page.getByTestId('guide-section').first())).toBeVisible({ timeout: 15_000 });
	if (await setup.isVisible()) {
		await expect(combobox(page, 'Model')).toBeEnabled();
		await choose(page, 'Model', /^Fast/);
		await pill(setup.getByLabel('Draw pictures'), true);
		await setup.getByRole('button', { name: 'Generate' }).click();
	}
	const section = page.getByTestId('guide-section').first();
	await pill(section.getByLabel('Reviewed'), false);
	const picture = section.getByTestId('illustration');
	await expect(picture.getByRole('button', { name: 'Play illustration' })).toBeEnabled({ timeout: 15_000 });
	const frame = picture.locator('iframe').first();
	await expect(frame).toHaveAttribute('sandbox', 'allow-scripts');
	const reach = await frame.contentFrame().locator('body').evaluate((_, url) => fetch(url).then(() => 'reached', () => 'blocked'), `${baseURL}/api/health`);
	expect(reach).toBe('blocked');

	// Play and pause; Explore opens it large, with the inspector; Escape closes it.
	await picture.getByRole('button', { name: 'Play illustration' }).click();
	await picture.getByRole('button', { name: 'Pause illustration' }).click();
	await expect(picture.getByRole('button', { name: 'Play illustration' })).toBeVisible();
	await picture.getByRole('button', { name: 'Explore diagram' }).click();
	const dialog = page.getByRole('dialog');
	await expect(dialog).toBeVisible();
	// The inspector: a component picked in the picture shows its details, and Clear lets it go.
	await dialog.locator('iframe').first().contentFrame().locator('[data-entity-id="retry"]').first().click();
	const details = dialog.getByRole('complementary', { name: 'Diagram details' });
	await expect(details.getByRole('button', { name: 'Clear diagram selection' })).toBeVisible();
	await expect(details).toContainText('Retry');
	await details.getByRole('button', { name: 'Clear diagram selection' }).click();
	await expect(details.getByRole('button', { name: 'Clear diagram selection' })).toHaveCount(0);
	await page.keyboard.press('Escape');
	await expect(page.getByRole('dialog')).toHaveCount(0);

	// pi fails: the guide says so, and the last guide stays; then it is written again.
	description = 'exit 1';
	try {
		await page.getByRole('button', { name: 'Regenerate' }).click();
		await page.getByRole('form', { name: 'Guide setup' }).getByRole('button', { name: 'Generate' }).click();
		await expect(page.getByRole('alert').filter({ hasText: 'The guide was not written.' })).toBeVisible({ timeout: 15_000 });
	} finally {
		description = 'Uploads retry.';
	}
	await page.getByRole('button', { name: 'Regenerate' }).click();
	await page.getByRole('form', { name: 'Guide setup' }).getByRole('button', { name: 'Generate' }).click();
	await expect(page.getByRole('alert').filter({ hasText: 'The guide was not written.' })).toHaveCount(0, { timeout: 15_000 });
	await expect(page.getByTestId('guide').getByRole('heading', { name: 'Retry uploads three times' })).toBeVisible();

	// explanation-options: the setup shows the options last sent, after a reload, and opening it starts no model call.
	await page.reload();
	await page.getByRole('button', { name: 'Regenerate' }).click();
	const again = page.getByRole('form', { name: 'Guide setup' });
	await expect(combobox(page, 'Model')).toContainText(/^Fast/);
	await expect(again.getByLabel('Draw pictures')).toBeChecked();
	await page.waitForTimeout(500);
	await expect(page.getByTestId('model-queue')).toHaveCount(0);

	expect(outside).toEqual([]);
});

test('on the Guide, w and the quiet options hide and show quiet changes in its diffs', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/guide/1?tab=guide');
	// Alone, it writes its own guide; after the tests above, it finds the last one's.
	const setup = page.getByRole('form', { name: 'Guide setup' });
	const guide = page.getByTestId('guide');
	await expect(setup.or(guide.getByTestId('guide-section').first())).toBeVisible({ timeout: 15_000 });
	if (await setup.isVisible()) {
		await expect(combobox(page, 'Model')).toBeEnabled();
		await choose(page, 'Model', /^Fast/);
		await setup.getByRole('button', { name: 'Generate' }).click();
	}
	const fmt = guide.getByLabel('src/fmt.ts', { exact: true });
	const chip = guide.getByTestId('quiet-chip');
	const hidden = async (on: boolean) => {
		await expect(fmt.getByTestId('quiet-file')).toHaveCount(on ? 1 : 0);
		await expect(fmt.getByTestId('diff-hunk')).toHaveCount(on ? 0 : 1);
	};
	await expect(fmt).toBeVisible({ timeout: 15_000 });
	await hidden(true);
	// The Changes tab is mounted too, hidden: only the Guide's control answers the key.
	await page.keyboard.press('w');
	await expect(chip.locator('summary')).toHaveText(/Quiet · off/);
	await hidden(false);
	await page.keyboard.press('w');
	await hidden(true);

	await chip.locator('summary').click();
	const set = (kind: string) => chip.getByText(`Hide ${kind}-only changes`).click();
	await set('formatting');
	await hidden(true);
	await set('whitespace');
	await hidden(false);
	await set('whitespace');
	await hidden(true);
	await set('whitespace');
	await set('formatting');
	await hidden(true);
	await page.keyboard.press('w');
	await hidden(false);
});

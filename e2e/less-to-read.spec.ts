// What a diff leaves out and what it says instead, at both sizes. Each test has a Local PR of its own.
import { devices, type Locator, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { expect, test } from './anvil.ts';
import { repo } from './goal.ts';
import { fits, ok, onComputer } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

/** A Local PR that changes each file from its first text to its second, and `renames` files of `kept` as they are: its Changes
 * tab's address. */
async function localPr(page: Page, files: Record<string, [string, string]>, renames: Record<string, string> = {}, kept: Record<string, string> = {}) {
	const dir = repo();
	const git = (...args: string[]) => execFileSync('git', args, { cwd: dir });
	const write = (side: 0 | 1) => {
		const texts = [...Object.entries(files).map(([path, t]) => [path, t[side]]), ...(side ? [] : Object.entries(kept))];
		for (const [path, text] of texts) {
			mkdirSync(dirname(join(dir, path)), { recursive: true });
			writeFileSync(join(dir, path), text);
		}
		if (side)
			for (const [from, to] of Object.entries(renames)) {
				mkdirSync(dirname(join(dir, to)), { recursive: true });
				git('mv', from, to);
			}
		git('add', '-A');
		git('commit', '-qm', side ? 'Change them' : 'The files');
	};
	write(0);
	git('checkout', '-q', '-b', 'feature');
	write(1);
	git('checkout', '-q', 'main');
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Less to read', body: 'Why.' });
	return `/local/pr?path=${encodeURIComponent(dir)}&n=1&tab=changes`;
}

/** A package-lock.json with these packages, by name. */
const npm = (packages: Record<string, { version: string; host?: string; integrity?: string }>) =>
	JSON.stringify(
		{
			name: 'app',
			lockfileVersion: 3,
			packages: Object.fromEntries([
				['', { name: 'app', dependencies: { react: `^${packages.react.version}` } }],
				...Object.entries(packages).map(([name, { version, host = 'registry.npmjs.org', integrity = `sha512-${name}${version}` }]) => [
					`node_modules/${name}`,
					{ version, resolved: `https://${host}/${name}/-/${name}-${version}.tgz`, integrity, license: 'MIT' }
				])
			])
		},
		null,
		2
	) + '\n';

test('a lock file stays collapsed and its bar says what changed, on a computer and a phone', async ({ page }) => {
	const old = { envify: { version: '1.0.0' }, 'js-tokens': { version: '4.0.0' }, react: { version: '18.2.0' }, scheduler: { version: '0.23.0' } };
	const bumped = { envify: { version: '1.1.0' }, 'js-tokens': { version: '4.0.1' }, 'left-pad': { version: '1.3.0' }, react: { version: '18.3.1' }, scheduler: { version: '0.23.2' } };
	const swapped = { ...old, react: { version: '18.2.0', host: 'npm.evil.example', integrity: 'sha512-OTHER' } };
	const url = await localPr(page, {
		'bumped/package-lock.json': [npm(old), npm(bumped)],
		'swapped/package-lock.json': [npm(old), npm(swapped)],
		'unknown/Gemfile.lock': ['a (1.0)\n', 'a (1.1)\n']
	});
	/** What each file's bar says. */
	const says: Record<string, string[]> = {
		'bumped/package-lock.json': ['Lock file', 'react 18.2.0 → 18.3.1 · 3 others updated · 1 new package: left-pad'],
		'swapped/package-lock.json': ['No package versions changed', 'Hash changed for the same version: react 18.2.0', 'Changed source: react 18.2.0 from npm.evil.example'],
		'unknown/Gemfile.lock': ['Lock file', '2 lines changed']
	};

	// On a phone, one file at a time: the words wrap, and the file waits to be opened whatever they say.
	const code = page.locator('[data-testid="diff-scroller"] [data-line]');
	const bar = page.getByTestId('quiet-lock');
	for (const [path, words] of Object.entries(says)) {
		await page.goto(`${url}&file=${encodeURIComponent(path)}`);
		await expect(page.getByTestId('changes-diff')).toHaveAttribute('data-path', path);
		for (const w of words) await expect(bar, path).toContainText(w);
		await expect(code).toHaveCount(0);
		await fits(page, path);
	}
	await expect(page.getByTestId('lock-risks')).toHaveCount(0);

	// On a computer, all of them.
	await onComputer(page, async () => {
		await page.goto(url);
		for (const [path, words] of Object.entries(says)) {
			const file = page.getByRole('region', { name: path });
			for (const w of words) await expect(file.getByTestId('quiet-lock'), path).toContainText(w);
			await expect(file.locator('[data-line]'), path).toHaveCount(0);
		}
		await expect(page.getByTestId('lock-risks')).toHaveCount(1);
		const file = page.getByRole('region', { name: 'swapped/package-lock.json' });
		await file.getByRole('button', { name: 'Show changes' }).click();
		await expect(file.locator('[data-line]').first()).toBeVisible();
	});
});

test('a moved block goes to its other end, on a computer and a phone', async ({ page }) => {
	const block = Array.from({ length: 6 }, (_, i) => `  totals.m${i} = readings[${i}].value * scale - offsets.get("m${i}");`);
	const edited = block.map((l, i) => (i === 2 ? l.replace('scale', 'other') : l));
	// The block sits below more code than a window holds, so a jump to it is seen.
	const above = Array.from({ length: 80 }, (_, i) => `export const n${i} = ${i};`);
	const file = (name: string, lines: string[]) => [...above, `export function ${name}(readings, totals) {`, '  start(totals);', ...lines, '  report(totals);', '}', ''].join('\n');
	const url = await localPr(page, {
		'src/from.ts': [file('first', block), file('first', [])],
		'src/to.ts': [file('second', []), file('second', edited)]
	});
	const to = 'Lines moved from src/from.ts:83 · 1 line edited';
	const from = 'Lines moved to src/to.ts:83 · 1 line edited';

	// On a phone the other end is another file's screen.
	const diff = page.getByTestId('changes-diff');
	const note = page.getByTestId('move-note');
	const dimmed = '[data-line][data-moved-line]';
	await page.goto(`${url}&file=${encodeURIComponent('src/to.ts')}`);
	await expect(note).toContainText(to);
	await expect(diff.locator(dimmed)).toHaveCount(5);
	await expect(diff.locator('[data-line="85"]:not([data-moved-line])')).toContainText('other');
	await fits(page, 'a moved block');
	await note.getByRole('button').tap();
	await expect(diff).toHaveAttribute('data-path', 'src/from.ts');
	await expect(note).toContainText(from);
	await expect(note).toBeInViewport();
	await expect(diff.locator(dimmed)).toHaveCount(5);

	// On a computer, another file of the same page.
	await onComputer(page, async () => {
		await page.goto(url);
		const at = (path: string) => page.getByRole('region', { name: path });
		await expect(at('src/to.ts').getByTestId('move-note')).toContainText(to);
		await expect(at('src/to.ts').locator(dimmed)).toHaveCount(5);
		await at('src/to.ts').getByTestId('move-note').getByRole('button').click();
		await expect(at('src/from.ts').getByTestId('move-note')).toContainText(from);
		await expect(at('src/from.ts').getByTestId('move-note')).toBeInViewport();
	});
});

/** 30 numbered lines, some of them replaced. */
const thirty = (edits: Record<number, string>) => Array.from({ length: 30 }, (_, i) => edits[i + 1] ?? `export const v${i + 1} = ${i + 1};`).join('\n') + '\n';
/** Three lines changed, each alone in its hunk or file: spaces, a comment, code. */
const SPACED = { 5: 'export const v5   =   5;' };
const LEVEL = 'How much to hide';
const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });

test("one choice sets how much is hidden and keeps today's switches, on a computer and a phone", async ({ page }) => {
	const url = await localPr(page, {
		'src/code.ts': [thirty({}), thirty({ 5: 'export const v5 = 0;' })],
		'src/note.ts': [thirty({ 5: '// one' }), thirty({ 5: '// two' })],
		'src/quote.ts': [thirty({ 5: "export const v5 = 'five';" }), thirty({ 5: 'export const v5 = "five";' })],
		'src/space.ts': [thirty({}), thirty(SPACED)]
	});
	/** The files hidden at each level. */
	const levels: Record<string, string[]> = { None: [], Light: ['src/space.ts'], Standard: ['src/quote.ts', 'src/space.ts'], More: ['src/note.ts', 'src/quote.ts', 'src/space.ts'] };
	const pressed = (group: Locator, name: string) => expect(group.locator('[aria-pressed=true]')).toHaveText(name ? [name] : []);
	const listed = (list: Locator, paths: string[]) => expect(list.getByRole('listitem')).toContainText(paths);
	/** A choice saved before there were levels: it keeps its values, and nothing writes to it. */
	const old = JSON.stringify({ layout: 'unified', wrap: true, quiet: { whitespace: false, formatting: false, comments: true, imports: false } });
	const saved = (key: string) => page.evaluate((k) => localStorage.getItem(k), key);

	const sheet = page.getByRole('dialog', { name: 'Hidden changes' });
	const phoneLevel = sheet.getByRole('group', { name: LEVEL });
	await page.goto(url);
	await button(page, 'Hidden changes').tap();
	await pressed(phoneLevel, 'Standard');
	await fits(page, 'the hidden changes');
	for (const [level, paths] of Object.entries(levels)) {
		await phoneLevel.getByRole('button', { name: level }).tap();
		await pressed(phoneLevel, level);
		await listed(sheet.getByTestId('hidden-list'), paths);
		await expect(sheet.getByRole('switch', { name: 'Hide comment-only changes' })).toBeChecked({ checked: level === 'More' });
	}
	await sheet.getByRole('switch', { name: 'Hide import-only changes' }).tap();
	await pressed(phoneLevel, '');
	await expect(sheet).toContainText('Custom: Your own choice of switches.');
	await phoneLevel.getByRole('button', { name: 'Light' }).tap();
	await page.reload();
	await button(page, 'Hidden changes').tap();
	await pressed(phoneLevel, 'Light');
	await page.evaluate((v) => localStorage.setItem('anvil-diff-appearance-phone', v), old);
	await page.reload();
	await button(page, 'Hidden changes').tap();
	await pressed(phoneLevel, '');
	await listed(sheet.getByTestId('hidden-list'), ['src/note.ts']);
	expect(await saved('anvil-diff-appearance-phone')).toBe(old);

	// The computer has its own choice.
	await onComputer(page, async () => {
		await page.goto(url);
		const chip = page.getByTestId('quiet-chip');
		const level = chip.getByRole('group', { name: LEVEL });
		await chip.locator('summary').click();
		await pressed(level, 'Standard');
		for (const [name, paths] of Object.entries(levels)) {
			await level.getByRole('button', { name }).click();
			await pressed(level, name);
			await listed(chip.getByTestId('hidden-list'), paths);
			for (const path of levels.More) await expect(page.getByRole('region', { name: path }).getByTestId('quiet-file'), `${name}: ${path}`).toHaveCount(paths.includes(path) ? 1 : 0);
		}
		await page.evaluate((v) => localStorage.setItem('anvil-diff-appearance', v), old);
		await page.reload();
		await chip.locator('summary').click();
		await pressed(level, '');
		await listed(chip.getByTestId('hidden-list'), ['src/note.ts']);
		expect(await saved('anvil-diff-appearance')).toBe(old);
	});
});

test('everything hidden is listed with why and can be shown, on a computer and a phone', async ({ page }) => {
	test.setTimeout(90_000);
	// A lock file renamed as it was: one bar, not a lock file's too.
	const moved = thirty({});
	const files: Record<string, [string, string]> = {
		'Gemfile.lock': ['a (1.0)\n', 'a (1.1)\n'],
		'src/mixed.ts': [thirty({}), thirty({ ...SPACED, 25: 'export const v25 = 0;' })],
		'src/read.txt': [thirty({}), thirty({ 5: 'five', 25: 'twenty-five' })],
		'src/space.ts': [thirty({}), thirty(SPACED)]
	};
	const url = await localPr(page, files, { 'kept/yarn.lock': 'moved/yarn.lock' }, { 'kept/yarn.lock': moved });
	const pr = { local: { path: new URL(url, 'http://x').searchParams.get('path') }, index: 1 };
	await ok(page, 'PrService/GetPr', { pr });
	await ok(page, 'PrService/SetViewed', { pr, paths: ['src/read.txt'], viewed: true });

	/** What the list says at first: 12 changed lines, of which one line of code shows (taken out and put in). */
	const rows: [string, string][] = [
		['Gemfile.lock', 'Lock file · 2 lines'],
		['moved/yarn.lock', 'Renamed, unchanged'],
		['src/mixed.ts', 'Whitespace only · L2–8 · 2 lines'],
		['src/read.txt', '2 changes read before · 4 lines'],
		['src/space.ts', 'Whitespace only · 2 lines']
	];
	const says = async (list: Locator, left: number, read: number) => {
		await expect(list.getByRole('status')).toHaveText(`You read ${read} of 12 changed lines`);
		await expect(list.getByRole('listitem')).toHaveCount(left);
	};
	const show = (list: Locator, path: string) => list.getByRole('listitem').filter({ hasText: path }).getByRole('button', { name: /^Show / });
	/** A line each change puts in, which shows once it is opened. */
	const line: Record<string, string> = { 'Gemfile.lock': 'a (1.1)', 'moved/yarn.lock': 'export const v1 = 1;', 'src/mixed.ts': 'v5   =   5', 'src/read.txt': 'five', 'src/space.ts': 'v5   =   5' };
	const reads = [4, 4, 6, 10, 12];

	const sheet = page.getByRole('dialog', { name: 'Hidden changes' });
	await page.goto(url);
	for (const [i, [path]] of rows.entries()) {
		await button(page, 'Hidden changes').tap();
		const list = sheet.getByTestId('hidden-list');
		await says(list, 5 - i, i ? reads[i - 1] : 2);
		if (!i) {
			for (const [n, words] of rows.entries()) for (const w of words) await expect(list.getByRole('listitem').nth(n)).toContainText(w);
			await fits(page, 'everything hidden');
		}
		await show(list, path).tap();
		await expect(sheet).toBeHidden();
		await expect(page.getByTestId('changes-diff')).toHaveAttribute('data-path', path);
		await expect(page.locator('[data-line]').filter({ hasText: line[path] }).first()).toBeInViewport();
		await page.getByTestId('open-file').tap();
	}
	await button(page, 'Hidden changes').tap();
	await says(sheet.getByTestId('hidden-list'), 0, 12);
	await expect(sheet).toContainText('Nothing is hidden.');

	// An open file's options have the same list; opening is for the visit.
	await page.goto(`${url}&file=${encodeURIComponent('src/space.ts')}`);
	await expect(page.getByTestId('quiet-file')).toBeVisible();
	await button(page, 'Diff options').tap();
	const options = page.getByRole('dialog', { name: 'Diff options' });
	await says(options.getByTestId('hidden-list'), 5, 2);
	await show(options.getByTestId('hidden-list'), 'src/space.ts').tap();
	await expect(page.getByTestId('quiet-file')).toHaveCount(0);

	await onComputer(page, async () => {
		await page.goto(url);
		const chip = page.getByTestId('quiet-chip');
		const list = chip.getByTestId('hidden-list');
		await chip.locator('summary').click();
		await says(list, 5, 2);
		for (const [i, [path]] of rows.entries()) {
			await show(list, path).click();
			await says(list, 4 - i, reads[i]);
			await expect(page.getByRole('region', { name: path }).locator('[data-line]').filter({ hasText: line[path] }).first()).toBeInViewport();
		}
		// Opened in the diff itself, it leaves the list as well.
		await page.reload();
		await page.getByRole('region', { name: 'src/space.ts' }).getByRole('button', { name: 'Show changes' }).click();
		await chip.locator('summary').click();
		await says(list, 4, 4);
	});
});

test('a reflowed call marks only its new argument, on a computer and a phone', async ({ page }) => {
	const url = await localPr(page, {
		'src/call.ts': ['const total = combine(alpha, beta);\n', 'const total = combine(\n  alpha,\n  beta,\n  gamma\n);\n'],
		// No grammar reads it: the renderer marks the words that differ, line by line.
		'src/call.zig': ['const total = combine(alpha, beta);\n', 'const total = combine(alpha, gamma);\n']
	});
	/** The marked words of the added lines, line by line. */
	const marked = (diff: Locator) =>
		diff.locator('[data-line-type="change-addition"][data-line]').evaluateAll((rows) => rows.map((r) => [...r.querySelectorAll('[data-diff-span]')].map((s) => s.textContent)));
	const only = [[], [], [','], ['gamma'], []];

	const diff = page.getByTestId('changes-diff');
	await page.goto(`${url}&file=${encodeURIComponent('src/call.ts')}`);
	await expect.poll(() => marked(diff)).toEqual(only);
	// The line reads as it did, and its tokens keep their colours.
	const line = diff.locator('[data-line-type="change-addition"][data-line="4"]');
	await expect(line).toHaveText('  gamma');
	await expect(line.locator('[data-diff-span]')).not.toHaveCSS('background-color', 'rgba(0, 0, 0, 0)');
	await expect(diff.locator('[data-line-type="change-deletion"] [data-diff-span]')).toHaveCount(0);
	await page.goto(`${url}&file=${encodeURIComponent('src/call.zig')}`);
	await expect(diff).toHaveAttribute('data-path', 'src/call.zig');
	await expect.poll(() => marked(diff)).toEqual([['gamma']]);

	await onComputer(page, async () => {
		await page.goto(url);
		await expect.poll(() => marked(page.getByRole('region', { name: 'src/call.ts' }))).toEqual(only);
		await expect.poll(() => marked(page.getByRole('region', { name: 'src/call.zig' }))).toEqual([['gamma']]);
	});
});

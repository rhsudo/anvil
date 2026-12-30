// What a diff leaves out and what it says instead, at both sizes. Each test has a Local PR of its own.
import { devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { expect, test } from './anvil.ts';
import { repo } from './goal.ts';
import { fits, ok, onComputer } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

/** A Local PR that changes each file from its first text to its second: its Changes tab's address. */
async function localPr(page: Page, files: Record<string, [string, string]>) {
	const dir = repo();
	const git = (...args: string[]) => execFileSync('git', args, { cwd: dir });
	const write = (side: 0 | 1) => {
		for (const [path, texts] of Object.entries(files)) {
			mkdirSync(dirname(join(dir, path)), { recursive: true });
			writeFileSync(join(dir, path), texts[side]);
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

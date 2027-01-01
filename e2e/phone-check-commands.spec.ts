// A repository's saved check commands on a phone, in WebKit (the computer's: check-commands.spec.ts).
import { devices } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { join } from 'node:path';
import { expect, test } from './anvil.ts';
import { above, fits, ok } from './phone.ts';
import { scratch } from './scratch.ts';

test.use({ ...devices['iPhone 15'], serverEnv: { PATH: `${join(import.meta.dirname, '../tests/fake-act')}:${process.env.PATH}` } });

test('commands are added, edited, reordered and removed on a phone', async ({ page }) => {
	const dir = scratch('phone-check-commands-');
	const git = (...args: string[]) => execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', ...args], { cwd: dir, encoding: 'utf8' });
	git('init', '-q', '-b', 'main');
	git('commit', '-q', '--allow-empty', '-m', 'base');
	git('checkout', '-qb', 'feature');
	git('commit', '-q', '--allow-empty', '-m', 'feature');
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await page.goto(`/local/review?path=${encodeURIComponent(dir)}&tab=checks`);

	const box = page.getByTestId('check-commands');
	const [name, command] = [page.getByLabel('Name', { exact: true }), page.getByLabel('Command line')];
	const tap = (button: string) => box.getByRole('button', { name: button, exact: true }).tap();
	const row = (of: string) => box.getByRole('button', { name: new RegExp(`^${of}`) });
	/** The saved commands, in order: each row's two lines. */
	const rows = box.getByRole('button').filter({ hasText: 'echo' });

	await expect(box.getByRole('heading')).toHaveText('No checks are set up');
	await expect(box).toContainText('Recommended: add CI files in .forgejo/workflows or .github/workflows.');
	await fits(page, 'no checks set up');

	await tap('Add command');
	await expect(command).toHaveAttribute('autocorrect', 'off');
	await expect(command).toHaveAttribute('autocapitalize', 'off');
	await fits(page, "a command's form");
	await above(page, 'a command', command, box.getByRole('button', { name: 'Save' }));
	await name.fill('Tests');
	await command.fill('echo tested');
	await tap('Save');
	await expect(rows).toHaveText([/Tests\s*echo tested/]);
	await expect(box.getByRole('heading')).toHaveText('Commands');

	// A refused save says why and keeps what was typed.
	await tap('Add command');
	await name.fill('Tests');
	await command.fill('echo linted');
	await tap('Save');
	await expect(box.getByRole('alert')).toHaveText('Not saved: Two commands are named "Tests".');
	await expect(command).toHaveValue('echo linted');
	await name.fill('Lint');
	await tap('Save');
	await expect(rows).toHaveText([/Tests/, /Lint/]);
	await fits(page, 'two commands');

	// Moved while it is edited: what was typed stays, and saves.
	await row('Lint').tap();
	await command.fill('echo linted twice');
	await tap('Move up');
	await expect(box.getByRole('button', { name: 'Move up' })).toBeDisabled();
	await expect(command).toHaveValue('echo linted twice');
	await fits(page, 'a command being edited');
	await tap('Save');
	await expect(rows).toHaveText([/Lint\s*echo linted twice/, /Tests/]);

	// A Local PR of the repository has them too.
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Feature' });
	await page.goto(`/local/pr?path=${encodeURIComponent(dir)}&n=1&tab=checks`);
	await expect(rows).toHaveText([/Lint\s*echo linted twice/, /Tests/]);
	// Changed somewhere else while its form is open: a refused Remove says why there, and the next one goes through.
	await row('Tests').tap();
	const was = [{ name: 'Lint', command: 'echo linted twice' }, { name: 'Tests', command: 'echo tested' }];
	await ok(page, 'LocalService/SaveCheckCommands', { path: dir, was, commands: [{ name: 'Lint', command: 'echo linted' }, was[1]] });
	await tap('Remove');
	await expect(box.getByRole('alert')).toContainText('the commands were changed somewhere else meanwhile');
	await expect(box.getByRole('alert')).toBeInViewport();
	await expect(rows).toHaveText([/Lint\s*echo linted\s*$/]);
	await tap('Remove');
	await expect(rows).toHaveText([/Lint/]);
	await expect(name).toHaveCount(0);
	expect(git('status', '--porcelain')).toBe('');
});

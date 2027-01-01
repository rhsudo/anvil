// "Keep pull requests in Anvil", on the Local page of a project whose origin is on the signed-in Forgejo: on a phone, in
// WebKit, and in a computer's window.
import { devices, type Page, type Route } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { basename } from 'node:path';
import { expect, restart, test } from './anvil.ts';
import { repo } from './goal.ts';
import { fits, ok, onComputer } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const NAME = 'Keep pull requests in Anvil';
let forgejo: Server;
let base = '';

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const path = (req.url ?? '').split('?')[0];
		res.setHeader('content-type', 'application/json');
		if (path === '/api/v1/version') return res.end(JSON.stringify({ version: '15.0.11' }));
		if (path === '/api/v1/user') return res.end(JSON.stringify({ login: 'me' }));
		res.statusCode = 404;
		res.end(JSON.stringify({ message: 'not found' }));
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});
test.afterAll(() => forgejo.close());

/** A repository Anvil has, its origin at `origin`. */
async function added(page: Page, origin: string) {
	const dir = repo();
	execFileSync('git', ['remote', 'add', 'origin', origin], { cwd: dir });
	const { path } = await ok(page, 'LocalService/AddRepo', { path: dir });
	return { path: path as string, name: basename(dir) };
}
async function signedIn(page: Page) {
	await ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base } });
	await ok(page, 'AuthService/SetToken', { token: 'e2e-keep-prs-token' });
}
const at = (path: string) => `/local?repo=${encodeURIComponent(path)}`;

test('the switch shows only for a project on Forgejo and is kept, on a computer and a phone', async ({ page }) => {
	const there = await added(page, `${base}/team/app.git`);
	const elsewhere = await added(page, 'https://elsewhere.example/team/app.git');
	const phone = page.getByRole('switch', { name: NAME });
	const where = page.getByTestId('remotes');
	const sync = page.getByRole('switch', { name: 'Always sync' });

	// Signed out, no project is on the signed-in Forgejo.
	await page.goto(at(there.path));
	await expect(sync).toBeVisible();
	await expect(phone).toHaveCount(0);
	await signedIn(page);

	// On the phone: off at first, and only on that project's page.
	await page.goto(at(elsewhere.path));
	await expect(sync).toBeVisible();
	await expect(phone).toHaveCount(0);
	await page.goto(at(there.path));
	await expect(phone).not.toBeChecked();
	await expect(where).toContainText('Forgejo · team/app');
	await fits(page, 'the switch');
	await phone.tap();
	await expect(phone).toBeEnabled();
	await expect(phone).toBeChecked();
	await expect(where).not.toContainText('Forgejo · team/app');

	// It stays over a restart.
	await restart(() => Promise.resolve());
	await page.goto(at(there.path));
	await expect(phone).toBeChecked();

	// Refused, it goes back and says why.
	const refuse = (r: Route) => r.fulfill({ status: 500, json: { code: 'internal', message: 'The disk is full.' } });
	await page.route('**/anvil.v1.LocalService/SetKeepPrs', refuse);
	await phone.tap();
	await expect(page.getByRole('alert').filter({ hasText: 'The disk is full.' })).toBeVisible();
	await expect(phone).toBeChecked();

	// The computer's page: the same switch, kept there too.
	await onComputer(page, async () => {
		await page.goto('/local');
		const one = page.getByRole('region', { name: there.name, exact: true });
		const box = one.getByRole('checkbox', { name: NAME });
		await expect(box).toBeChecked();
		await expect(one.getByTestId('remotes')).toContainText('PRs: Local');
		await box.click();
		await expect(page.getByText('The disk is full.')).toBeVisible();
		await expect(box).toBeChecked();
		await page.unroute('**/anvil.v1.LocalService/SetKeepPrs');
		await box.click();
		await expect(one.getByTestId('remotes')).toContainText('PRs: Forgejo · team/app');
		await expect(box).toBeEnabled();
		await page.reload();
		await expect(box).not.toBeChecked();
		const other = page.getByRole('region', { name: elsewhere.name, exact: true });
		await expect(other.getByRole('checkbox', { name: 'Always sync' })).toBeVisible();
		await expect(other.getByRole('checkbox', { name: NAME })).toHaveCount(0);
	});
});

test('the switch says when main reaches Forgejo', async ({ page }) => {
	const { path, name } = await added(page, `${base}/team/app.git`);
	await signedIn(page);
	const says = 'On: new pull requests stay in Anvil, and main reaches Forgejo only when you press Push or have Always sync on.';
	await page.goto(at(path));
	await expect(page.getByText(says)).toBeVisible();
	await expect(page.getByRole('switch', { name: NAME })).toHaveAccessibleDescription(says);
	await onComputer(page, async () => {
		await page.goto('/local');
		const one = page.getByRole('region', { name, exact: true });
		await expect(one.getByText(says)).toBeVisible();
		await expect(one.getByRole('checkbox', { name: NAME })).toHaveAccessibleDescription(says);
	});
});

import { expect, test } from './anvil.ts';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

const TOKEN = 'e2e-token-3c9d';

// A Forgejo that accepts one token. The Anvil server calls it, not the browser.
let forgejo: Server;
let forgejoUrl = '';

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const path = req.url?.split('?')[0]; // forgejo-api always appends '?'
		res.setHeader('content-type', 'application/json');
		if (path === '/api/v1/version') return res.end('{"version":"11.0.1"}');
		if (path === '/api/v1/user' && req.headers.authorization === `token ${TOKEN}`)
			return res.end('{"login":"reviewer"}');
		res.statusCode = 401;
		res.end('{"message":"user does not exist"}');
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	forgejoUrl = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});

test.afterAll(() => forgejo.close());

test('sign in with a token, survive a reload, sign out', async ({ page }) => {
	await page.goto('/?section=forgejo');
	const auth = page.getByTestId('auth');
	await expect(auth).toHaveText('Not signed in');

	await page.getByLabel('Forgejo base URL').fill(forgejoUrl);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');

	const field = page.getByLabel(/access token/);
	await field.fill('wrong');
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(auth).toContainText('rejected the token');
	await expect(field).toHaveValue('wrong');

	await field.fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(auth).toHaveText('Signed in as reviewer · Forgejo 11.0.1');
	await expect(field).toHaveValue('');

	await page.reload();
	await expect(auth).toHaveText('Signed in as reviewer · Forgejo 11.0.1');
	await expect(field).toHaveValue('');
	expect(await page.content()).not.toContain(TOKEN);

	await page.getByRole('button', { name: 'Sign out' }).click();
	await expect(auth).toHaveText('Not signed in');
});

test('saving a different base URL signs out', async ({ page }) => {
	await page.goto('/?section=forgejo');
	const auth = page.getByTestId('auth');
	await page.getByLabel('Forgejo base URL').fill(forgejoUrl);
	await page.getByRole('button', { name: 'Save' }).click();
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(auth).toHaveText('Signed in as reviewer · Forgejo 11.0.1');

	await page.getByLabel('Forgejo base URL').fill(forgejoUrl.replace('127.0.0.1', 'localhost'));
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(auth).toHaveText('Not signed in');
});

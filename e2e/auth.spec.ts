import { expect, test } from './anvil.ts';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { join } from 'node:path';
import { api, setCommands } from './goal.ts';
import { scratch } from './scratch.ts';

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

	// Said before the sign-out and after it: Anvil forgets the token, Forgejo doesn't.
	const revoke = page.getByText('The token itself works until you revoke it in Forgejo.');
	await expect(revoke).toBeVisible();
	await page.getByRole('button', { name: 'Sign out' }).click();
	await expect(auth).toHaveText('Not signed in');
	await expect(revoke).toBeVisible();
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

// Sign out revokes every agent's access to Anvil, the point of contact's included, so it asks while one runs.
test('Sign out asks first only while an agent session runs', async ({ page }) => {
	await setCommands(page, `node ${JSON.stringify(join(import.meta.dirname, '../tests/fake-cli/fake-cli.mjs'))}`);
	await page.goto('/?section=forgejo');
	const auth = page.getByTestId('auth');
	const signOut = page.getByRole('button', { name: 'Sign out' });
	const signIn = async () => {
		await page.getByLabel(/access token/).fill(TOKEN);
		await page.getByRole('button', { name: 'Sign in' }).click();
		await expect(auth).toContainText('Signed in as reviewer');
	};
	const cleared: string[] = [];
	page.on('request', (r) => {
		if (r.url().endsWith('/ClearToken')) cleared.push(r.url());
	});
	const asked: string[] = [];
	let accept = false;
	page.on('dialog', (d) => {
		asked.push(d.message());
		void (accept ? d.accept() : d.dismiss());
	});
	await page.getByLabel('Forgejo base URL').fill(forgejoUrl);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
	await signIn();

	// A shell is no agent: no question.
	const cwd = scratch('sign-out-');
	const start = async (kind: string) => (await (await api(page, 'TerminalService/StartTerminal', { kind, cwd })).json()).session.id as string;
	const ids = [await start('shell')];
	try {
		await expect(page.getByTestId('terminal-count')).toHaveText('terminals 1');
		await signOut.click();
		await expect(auth).toHaveText('Not signed in');
		expect(asked).toEqual([]);
		expect(cleared).toHaveLength(1);

		await signIn();
		ids.push(await start('claude'));
		await expect(page.getByTestId('terminal-count')).toHaveText('terminals 2');
		await signOut.click();
		expect(asked).toHaveLength(1);
		expect(asked[0]).toContain("Every running agent loses Anvil's tools until you restart it.");
		await expect(auth).toContainText('Signed in as reviewer');
		expect(cleared).toHaveLength(1);

		accept = true;
		await signOut.click();
		await expect(auth).toHaveText('Not signed in');
		expect(cleared).toHaveLength(2);
	} finally {
		for (const id of ids) await api(page, 'TerminalService/StopTerminal', { id });
		await setCommands(page, '');
	}
	// Until the list has seen the agent end, the next test's Sign out would ask too.
	await expect(page.getByTestId('terminal-count')).toHaveCount(0);
});

test('a sign-out whose revoke fails says so and shows the reader signed out', async ({ page }) => {
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(forgejoUrl);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	const auth = page.getByTestId('auth');
	await expect(auth).toContainText('Signed in as reviewer');

	// The server clears the token, then fails to write the new key.
	const why = 'You are signed out. Agents still have their access: no space left';
	await page.route('**/ClearToken', async (route) => {
		await route.fetch();
		await route.fulfill({ status: 400, json: { code: 'failed_precondition', message: why } });
	});
	const signOut = page.getByRole('button', { name: 'Sign out' });
	await signOut.click();
	await expect(auth).toHaveText(why);
	await expect(signOut).toHaveCount(0);
});

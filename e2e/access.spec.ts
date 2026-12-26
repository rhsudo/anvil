// Browser access (Settings › Browser access): turning it on, a sign-in's end, VS Code in a signed-in browser and on a
// phone, and this Anvil's name. What the check refuses is in crates/server/tests/server/access.rs.
import { devices, type Page } from '@playwright/test';
import { access, expect, PASSWORD, test } from './anvil.ts';
import { command, installTheme, openWorkbench, repo, review, THEME, uninstallExtension } from './workbench.ts';

/** No sign-in: a browser Anvil has never seen. */
const stranger = { storageState: { cookies: [], origins: [] } };

async function signIn(page: Page, password = PASSWORD) {
	await page.getByLabel('Password').fill(password);
	await page.getByRole('button', { name: 'Sign in' }).click();
}

test('turning browser access on gives an address that takes the password', async ({ page, browser, baseURL }) => {
	// A browser can't open Settings while access is off, so this page is told that it is; what its buttons ask of Anvil
	// is kept, then done as the app's window would.
	const asked: { method: string; body: Record<string, unknown> }[] = [];
	let real: Record<string, unknown> = {};
	await page.route('**/anvil.v1.AccessService/*', async (route) => {
		const method = route.request().url().split('/').at(-1) ?? '';
		if (method === 'GetAccess') real = ((await (await route.fetch()).json()) as { access: Record<string, unknown> }).access;
		else asked.push({ method, body: route.request().postDataJSON() as Record<string, unknown> });
		const on = method === 'SetAccess';
		await route.fulfill({ json: { access: { ...real, state: on ? 'ACCESS_STATE_THIS_MAC' : 'ACCESS_STATE_OFF', passwordSet: method !== 'GetAccess' } } });
	});
	await page.goto('/?section=browser-access');
	await expect(page.getByTestId('access-state')).toHaveText('Off');
	await expect(page.getByTestId('access-address')).toHaveCount(0);
	const turnOn = page.getByRole('button', { name: 'Turn on' });
	await expect(turnOn, 'there is no password yet').toBeDisabled();

	await page.getByRole('button', { name: 'Generate' }).click();
	const password = (await page.getByTestId('generated-password').textContent()) ?? '';
	expect(password).toMatch(/^([a-z2-9]{5}-){4}[a-z2-9]{5}$/);
	await turnOn.click();
	await expect(page.getByTestId('access-state')).toHaveText('On, for this Mac only');
	expect(asked).toEqual([
		{ method: 'SetPassword', body: { password } },
		{ method: 'SetAccess', body: { state: 'ACCESS_STATE_THIS_MAC' } }
	]);
	const address = (await page.getByTestId('access-address').textContent()) ?? '';
	expect(address).toBe(baseURL);

	access('off');
	access('password', password);
	const other = await browser.newContext(stranger);
	const visit = await other.newPage();
	await visit.goto(address);
	await expect(visit.getByText('Browser access is off')).toBeVisible();
	access('on');
	await visit.goto(`${address}/goals`);
	await signIn(visit, 'not-it');
	await expect(visit.getByRole('alert')).toHaveText('Wrong password.');
	await signIn(visit, password);
	await expect(visit).toHaveURL(`${address}/goals`);
	await expect(visit).toHaveTitle(/^Goals · /);
	await other.close();
});

test('a browser changes the password with the current one, and signs in again', async ({ page }) => {
	await page.goto('/?section=browser-access');
	await expect(page.getByTestId('access-state')).toHaveText('On, for this Mac only');
	await page.getByLabel('New password').fill('another-one');
	await page.getByLabel('Current password').fill('not-it');
	await page.getByRole('button', { name: 'Change password' }).click();
	await expect(page.getByRole('alert')).toHaveText('Wrong password.');
	await page.getByLabel('Current password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Change password' }).click();
	await expect(page).toHaveURL(/\/sign-in\?to=/);
	await signIn(page, 'another-one');
	await expect(page.getByTestId('access-state')).toHaveText('On, for this Mac only');
});

test('a browser whose sign-in ended goes to the password page, and back to where it was', async ({ page, request }) => {
	await page.goto('/goals?all=1');
	await expect(page).toHaveTitle(/^Goals · /);
	expect((await request.post('/api/anvil.v1.AccessService/SignOutEverywhere', { data: {} })).ok()).toBe(true);
	// By itself: the page's next call, of whatever kind, is refused.
	await expect(page).toHaveURL('/sign-in?to=%2Fgoals%3Fall%3D1', { timeout: 30_000 });
	await signIn(page);
	await expect(page).toHaveURL('/goals?all=1');
	await expect(page).toHaveTitle(/^Goals · /);
});

test('a signed-in browser opens VS Code and a Markdown preview', async ({ browser, baseURL }) => {
	test.setTimeout(240_000);
	installTheme();
	try {
		// A sign-in is for one host name, and VS Code's webviews come from a second port: by either name, both are signed in.
		for (const base of [baseURL ?? '', (baseURL ?? '').replace('127.0.0.1', 'localhost')]) {
			const context = await browser.newContext({ ...stranger, baseURL: base });
			const page = await context.newPage();
			await page.goto('/');
			await signIn(page);
			await expect(page.getByTestId('anvil-name')).toBeVisible();
			const wb = await openWorkbench(page, repo());
			await wb.getByRole('treeitem', { name: 'README.md' }).dblclick();
			await command(page, wb, 'Markdown: Open Preview to the Side');
			const preview = wb.frameLocator('iframe.webview').first().frameLocator('iframe#active-frame');
			await expect(preview.getByRole('heading', { name: 'Hello from the workbench' })).toBeVisible({ timeout: 30_000 });

			await wb.getByRole('tab', { name: /^Extensions/ }).click();
			await wb.locator('.extension-list-item', { hasText: 'Anvil E2E Theme' }).first().click({ timeout: 30_000 });
			const details = wb.frameLocator('iframe.webview').last().frameLocator('iframe#active-frame');
			await expect(details.getByRole('heading', { name: 'About the E2E theme' })).toBeVisible({ timeout: 30_000 });
			await context.close();
		}
	} finally {
		uninstallExtension(THEME);
	}
});

test('a phone is told to open VS Code on a computer', async ({ browser, baseURL, page }) => {
	const dir = repo();
	const { defaultBrowserType: _, ...iPhone } = devices['iPhone 15'];
	const phone = await browser.newContext({ ...iPhone, baseURL });
	const small = await phone.newPage();
	const loaded: string[] = [];
	small.on('request', (r) => /\/workbench|WorkbenchService/.test(new URL(r.url()).pathname) && loaded.push(r.url()));
	small.on('websocket', (w) => w.url().includes('/workbench') && loaded.push(w.url()));
	await small.goto(review(dir));
	const told = small.getByTestId('open-on-computer');
	await expect(told).toContainText('Open VS Code on a computer');
	await small.waitForTimeout(2000);
	expect(loaded).toEqual([]);
	// The page VS Code has to itself: nothing after the page.
	await small.goto(`/workbench?path=${encodeURIComponent(dir)}`);
	await expect(told).toBeVisible();
	await small.waitForTimeout(2000);
	expect(loaded).toEqual([`${baseURL}/workbench?path=${encodeURIComponent(dir)}`]);
	await phone.close();

	// The same address on a computer starts it.
	const starts = page.waitForRequest(/StartWorkbench$/);
	await page.goto(review(dir));
	await starts;
	await expect(page.getByTestId('open-on-computer')).toHaveCount(0);
});

test('the name shows on the password page and in the app', async ({ page, browser, baseURL }) => {
	await page.goto('/?section=browser-access');
	const field = page.getByLabel("This Anvil's name");
	const own = await field.inputValue();
	expect(own, "the machine's own name, until it is changed").not.toBe('');
	await expect(page).toHaveTitle(`Settings · ${own} · Anvil`);

	const name = 'Studio <b>& "co"';
	await field.fill(name);
	await field.press('Enter');
	await expect(page.getByTestId('anvil-name')).toHaveText(name);
	await expect(page).toHaveTitle(`Settings · ${name} · Anvil`);
	const tabs = page.getByRole('tablist', { name: 'Open tabs' });
	for (const [path, title] of [['/goals', 'Goals'], ['/inbox', 'Inbox'], ['/work', 'Work queue'], ['/queue', 'Pull requests'], ['/issues', 'Issues'], ['/overview', 'Overview'], ['/local', 'Local']]) {
		await page.goto(path);
		await expect(page).toHaveTitle(`${title} · ${name} · Anvil`);
		// Anvil's own tabs are all this Anvil's: they leave it out.
		await expect(tabs.getByRole('tab', { selected: true })).toHaveText(title);
	}

	const other = await browser.newContext({ ...stranger, baseURL });
	const visit = await other.newPage();
	await visit.goto('/');
	await expect(visit).toHaveTitle(`${name} · Anvil`);
	await expect(visit.getByText(name, { exact: true })).toBeVisible();
	await other.close();

	await page.goto('/?section=browser-access');
	await field.fill('');
	await field.press('Enter');
	await expect(page.getByTestId('anvil-name')).toHaveText(own);
});

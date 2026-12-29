// Browser access (Settings › Browser access): turning it on, a sign-in's end, VS Code in a signed-in browser and on a
// phone, and this Anvil's name. What the check refuses is in crates/server/tests/server/access.rs.
import { existsSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { devices, type Page } from '@playwright/test';
import { access, cookieFrom, expect, PASSWORD, streamsOverHttp, test } from './anvil.ts';
import { command, installTheme, openWorkbench, repo, review, THEME, uninstallExtension } from './workbench.ts';

/** Tailscale's stand-in keeps its state beside itself, so it runs from here. */
const tailscale = mkdtempSync(join(tmpdir(), 'anvil-fake-tailscale-'));
symlinkSync(join(import.meta.dirname, '../tests/fake-tailscale/tailscale.mjs'), join(tailscale, 'tailscale'));
test.use({ serverEnv: { ANVIL_TAILSCALE: join(tailscale, 'tailscale') } });
test.afterAll(() => rmSync(tailscale, { recursive: true, force: true }));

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
	await streamsOverHttp(page);
	await page.route('**/anvil.v1.AccessService/*', async (route) => {
		const method = route.request().url().split('/').at(-1) ?? '';
		if (method === 'WatchAccess') return route.abort();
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
	// A local review's VS Code tab is its Changes on a phone.
	await expect(small.getByRole('navigation', { name: 'Local review' }).getByRole('link', { name: /^Changes/ })).toHaveAttribute('aria-current', 'page');
	await small.waitForTimeout(2000);
	expect(loaded).toEqual([]);
	// The page VS Code has to itself: nothing after the page.
	await small.goto(`/workbench?path=${encodeURIComponent(dir)}`);
	await expect(told).toContainText('Open VS Code on a computer');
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
	// On an iPhone's home screen too.
	await expect(page.locator('meta[name="apple-mobile-web-app-title"]')).toHaveAttribute('content', name);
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

test('Tailscale shows what it will add and waits for an OK', async ({ page, browser, baseURL }) => {
	const name = 'studio.tail1234.ts.net';
	const put = (file: string, value: unknown) => writeFileSync(join(tailscale, file), JSON.stringify(value));
	const pages = () => {
		const file = join(tailscale, 'serve.json');
		const config = existsSync(file) ? (JSON.parse(readFileSync(file, 'utf8')) as { Web?: object } | null) : null;
		return Object.keys(config?.Web ?? {});
	};
	put('status.json', { BackendState: 'Stopped' });
	// As the app's pane, which stays in whatever browser access does.
	const pane = cookieFrom(await fetch(`${baseURL}/workbench?ticket=${access('ticket')}`, { redirect: 'manual' }));
	const app = await browser.newContext({ storageState: { cookies: [pane], origins: [] }, baseURL });
	const settings = await app.newPage();
	await settings.goto('/?section=browser-access');
	const box = settings.getByTestId('access-tailscale');

	// It can't yet: why, and Retry once that is put right.
	await box.getByRole('button', { name: 'Set up' }).click();
	await expect(box.getByRole('alert')).toContainText("Tailscale isn't connected on this machine.");
	put('status.json', { BackendState: 'Running', Self: { DNSName: `${name}.` }, CertDomains: [name] });
	await box.getByRole('button', { name: 'Retry' }).click();
	await expect(box).toContainText(`Anvil https://${name}`);
	await expect(box).toContainText(`VS Code previews https://${name}:8443`);
	await expect(box).toContainText('public certificate log');
	// Nothing before the OK, and nothing without it.
	await settings.waitForTimeout(1000);
	expect(pages()).toEqual([]);
	await box.getByRole('button', { name: 'Cancel' }).click();
	await expect(box.getByRole('button', { name: 'Set up' })).toBeVisible();
	expect(pages()).toEqual([]);

	// Agreed, and the first call fails: the reason, and what was added is gone.
	put('hold', '');
	put('fail.json', ['call', 'no certificate today']);
	await box.getByRole('button', { name: 'Set up' }).click();
	await box.getByRole('button', { name: 'Add to Tailscale' }).click();
	await expect(box.getByRole('alert')).toContainText('no certificate today');
	expect(pages()).toEqual([]);
	await expect(settings.getByTestId('access-state')).toHaveText('On, for this Mac only');

	// Again: it says what it is doing, then where Anvil is.
	rmSync(join(tailscale, 'fail.json'));
	await page.goto('/?section=browser-access');
	await box.getByRole('button', { name: 'Retry' }).click();
	await box.getByRole('button', { name: 'Add to Tailscale' }).click();
	await expect(box.getByRole('status')).toContainText('Connecting for the first time');
	// Any page of it says so, not only the one that asked.
	await expect(page.getByTestId('access-tailscale').getByRole('status')).toContainText('Connecting for the first time');
	rmSync(join(tailscale, 'hold'));
	await expect(settings.getByTestId('access-state')).toHaveText('On, through Tailscale');
	await expect(settings.getByTestId('access-address')).toHaveText(`https://${name}`);
	await expect(box).toHaveCount(0);
	expect(pages()).toEqual([`${name}:443`, `${name}:8443`]);
	// A browser on this Mac is told where Anvil is now.
	await expect(page.getByRole('link', { name: `https://${name}` })).toBeVisible();

	settings.on('dialog', (d) => void d.accept());
	await settings.getByRole('button', { name: 'Turn off' }).click();
	await expect.poll(pages).toEqual([]);
	await app.close();
});

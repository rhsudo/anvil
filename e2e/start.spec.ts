// Where Anvil opens: the plain address on a phone, on a computer and in the app's window, and old links to Settings.
import { devices, type Page } from '@playwright/test';
import { expect, PASSWORD, test } from './anvil.ts';
import { title } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

test("a phone's plain address opens the Inbox, and Back doesn't return to it", async ({ page }) => {
	await page.goto('/more');
	await expect(title(page)).toHaveText('More');
	await page.goto('/');
	await expect(page).toHaveURL('/inbox');
	await expect(title(page)).toHaveText('Inbox');
	await page.goBack();
	await expect(page).toHaveURL('/more');
});

test('Settings has its own address, and an old link still opens its section', async ({ page }) => {
	await page.goto('/settings');
	await expect(title(page)).toHaveText('Settings');
	await expect(page).toHaveURL('/settings');
	await page.goto('/?section=ai');
	await expect(title(page)).toHaveText('AI');
	await expect(page).toHaveURL('/settings?section=ai');
});

test('signing in from the plain address on a phone ends in the Inbox', async ({ browser, baseURL }) => {
	const stranger = await browser.newContext({ ...devices['iPhone 15'], baseURL, storageState: { cookies: [], origins: [] } });
	const page = await stranger.newPage();
	await page.goto('/');
	await page.getByLabel('Password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page).toHaveURL('/inbox');
	await expect(title(page)).toHaveText('Inbox');
	await stranger.close();
});

test("a computer's plain address opens Settings", async ({ page }) => {
	await page.setViewportSize({ width: 1280, height: 720 });
	await page.goto('/');
	await expect(page).toHaveURL('/settings');
	await expect(page.getByRole('navigation', { name: 'Settings sections' })).toBeVisible();
	await expect(page.getByRole('navigation', { name: 'Anvil' }).getByRole('link', { name: 'Settings', exact: true })).toHaveAttribute('aria-current', 'page');
});

/** The app's window as far as the page asks: its calls to Anvil fail, and the restore of a plain page makes none. */
async function openApp(page: Page, saved: string | null) {
	await page.addInitScript((saved) => {
		Object.assign(window, {
			__TAURI_INTERNALS__: {
				metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } },
				transformCallback: () => 0,
				invoke: () => Promise.reject(new Error('no app here'))
			}
		});
		if (saved) localStorage.setItem('anvil.screen', saved);
	}, saved);
	await page.setViewportSize({ width: 1280, height: 720 });
	await page.goto('/');
}

for (const [saved, opens] of [['/goals', '/goals'], ['/', '/settings'], ['/?section=ai', '/settings?section=ai'], [null, '/settings']] as const) {
	test(`the app, left on ${saved ?? 'nothing'}, opens on ${opens}`, async ({ page }) => {
		await openApp(page, saved);
		await expect(page).toHaveURL(opens);
		if (opens === '/goals') await expect(page).toHaveTitle(/^Goals/);
		else await expect(page.getByRole('navigation', { name: 'Settings sections' })).toBeVisible();
	});
}

// Feature flags: Settings › Features switches one, and `github` shows the GitHub adapter. Each test leaves `github` off.
import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';

const features = async (page: Page) => {
	await page.goto('/?section=features');
	const github = page.getByRole('switch', { name: 'github', exact: true });
	await expect(github).toBeVisible();
	return github;
};
const section = (page: Page) => page.locator('section').filter({ has: page.getByRole('heading', { name: 'Features' }) });

test('Settings › Features switches a flag and keeps it', async ({ page }) => {
	let github = await features(page);
	await expect(page.getByRole('switch')).toHaveCount(1);
	await expect(github).not.toBeChecked();
	await expect(section(page)).toContainText('GitHub in Settings › Adapters.');
	await expect(section(page)).toContainText('Default: off. Not changed.');

	// A refused save says why, and the switch goes back.
	await page.route('**/api/anvil.v1.SettingsService/SetFlag', (route) =>
		route.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ code: 'internal', message: 'the disk is full' }) })
	);
	await github.click();
	await expect(page.getByRole('alert')).toHaveText('Not saved: the disk is full');
	await expect(github).not.toBeChecked();
	await expect(section(page)).toContainText('Not changed.');
	await page.unroute('**/api/anvil.v1.SettingsService/SetFlag');

	// Saved at once: nothing presses Save, and a reload keeps it. An edit elsewhere stays unsaved.
	await page.getByRole('link', { name: 'Forgejo', exact: true }).click();
	await page.getByLabel('Forgejo base URL').fill('https://forge.example');
	await page.getByRole('link', { name: 'Features', exact: true }).click();
	await github.click();
	await expect(section(page)).not.toContainText('Not changed.');
	await expect(github).toBeChecked();
	await expect(page.getByRole('alert')).toHaveCount(0);
	await expect(page.getByTestId('unsaved')).toBeVisible();
	page.on('dialog', (d) => void d.accept());
	await page.reload();
	github = await features(page);
	await expect(github).toBeChecked();

	// Off again is the reader's choice, no longer the default untouched.
	await github.click();
	await expect(github).not.toBeChecked();
	await expect(github).toBeEnabled();
	github = await features(page);
	await expect(github).not.toBeChecked();
	await expect(section(page)).toContainText('Default: off.');
	await expect(section(page)).not.toContainText('Not changed.');
});

/** Shows the two sections with a stream of their own, each live, then leaves them: a stream left open would hold a connection. */
async function visitStreams(page: Page) {
	await page.goto('/?section=diagnostics');
	await expect(page.getByTestId('tick')).not.toHaveText('0');
	await page.getByRole('link', { name: 'Session tools', exact: true }).click();
	await expect(page.getByRole('button', { name: 'Install missing' })).toBeEnabled();
	await page.getByRole('link', { name: 'Adapters', exact: true }).click();
	await expect(page.getByTestId('adapter-forgejo')).toBeVisible();
}

test('The github flag shows the GitHub adapter', async ({ page, context }) => {
	// A second tab, open on the adapters all along: it follows each switch without a reload. In the same browser context,
	// so both share the browser's six connections.
	const other = await context.newPage();
	await visitStreams(other);
	const row = other.getByTestId('adapter-github');

	await visitStreams(page);
	await page.getByRole('link', { name: 'Features', exact: true }).click();
	const github = page.getByRole('switch', { name: 'github', exact: true });
	await expect(github).not.toBeChecked();
	// The flags have come to the other tab too: its Features section lists them.
	await other.getByRole('link', { name: 'Features', exact: true }).click();
	await expect(other.getByRole('switch', { name: 'github', exact: true })).toBeVisible();
	await other.getByRole('link', { name: 'Adapters', exact: true }).click();
	await expect(other.getByTestId('adapter-forgejo')).toBeVisible();
	await expect(row).toHaveCount(0);

	await github.click();
	await expect(row).toContainText('Not available yet');
	await expect(row.getByRole('link')).toHaveCount(0);
	await expect(row.getByRole('button')).toHaveCount(0);

	await github.click();
	await expect(row).toHaveCount(0);
	await other.close();
});

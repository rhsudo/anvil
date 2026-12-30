// A pressed button that calls Anvil (press, packages/design-system/src/press.ts), the same at both sizes: press.spec.ts
// runs these on a computer, phone-press.spec.ts on a phone.
import type { Page } from '@playwright/test';
import { expect, test } from './anvil.ts';
import { api, repo } from './goal.ts';
import { ok } from './phone.ts';

const queue = (page: Page) => page.getByRole('button', { name: 'Queue as one-shot', exact: true });
const other = (page: Page) => page.getByRole('button', { name: 'Not ready', exact: true });
const width = async (page: Page) => (await queue(page).boundingBox())!.width;
const ADD = '**/anvil.v1.WorkService/AddWork';

/** A bug marked ready, on its page: it can be queued. */
async function open(page: Page) {
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	const id = (await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Sort the notes', body: 'By date.' })).issue.id as string;
	await ok(page, 'IssueService/SetIssueReady', { id, ready: true });
	await page.goto(`/local/issue?id=${id}`);
	await expect(queue(page)).toBeEnabled();
	return dir;
}

/** It says it is busy, a ring turns in it, it can't be pressed, and what conflicts with it is off. */
async function works(page: Page, wide: number) {
	await expect(queue(page)).toHaveAttribute('aria-busy', 'true');
	await expect(queue(page)).toBeDisabled();
	await expect(other(page)).toBeDisabled();
	await expect(other(page)).not.toHaveAttribute('aria-busy', 'true');
	expect(await queue(page).evaluate((e) => getComputedStyle(e, '::after').animationName)).not.toBe('none');
	expect(await width(page)).toBe(wide);
}
async function back(page: Page, wide: number, timeout?: number) {
	await expect(queue(page)).not.toHaveAttribute('aria-busy', 'true', { timeout });
	await expect(queue(page)).toBeEnabled();
	await expect(other(page)).toBeEnabled();
	expect(await width(page)).toBe(wide);
}

export function pressTests() {
	test('a pressed button spins and stays off until its result shows, and a second press sends nothing', async ({ page }) => {
		const dir = await open(page);
		let calls = 0;
		let release!: () => void;
		const held = new Promise<void>((r) => (release = r));
		await page.route(ADD, async (route) => {
			calls++;
			await held;
			await route.continue();
		});
		const wide = await width(page);
		await queue(page).click();
		await works(page, wide);
		await queue(page).click({ force: true });
		await queue(page).dispatchEvent('click');
		release();
		await expect(page.getByTestId('queued')).toHaveText('Queued: next in its repository, as a one-shot');
		await expect(queue(page)).toHaveCount(0);
		await expect(other(page)).toBeEnabled();
		expect(calls).toBe(1);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	});

	test('two presses at once send one call', async ({ page }) => {
		const dir = await open(page);
		let calls = 0;
		await page.route(ADD, (route) => {
			calls++;
			return route.continue();
		});
		await queue(page).evaluate((e: HTMLElement) => (e.click(), e.click()));
		await expect(page.getByTestId('queued')).toBeVisible();
		expect(calls).toBe(1);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	});

	test('a refused call gives the button back, with the reason', async ({ page }) => {
		const dir = await open(page);
		let release!: () => void;
		const held = new Promise<void>((r) => (release = r));
		await page.route(ADD, async (route) => {
			await held;
			await route.fulfill({ status: 400, json: { code: 'failed_precondition', message: 'Not now.' } });
		});
		const wide = await width(page);
		await queue(page).click();
		await works(page, wide);
		release();
		await expect(page.getByRole('alert').filter({ hasText: 'Not now.' })).toBeVisible();
		await back(page, wide);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	});

	test('answered before the page shows the result, the button stays busy, but not for ever', async ({ page }) => {
		const dir = await open(page);
		// Anvil never hears of it, so the queue's stream never shows it.
		await page.route(ADD, (route) => route.fulfill({ json: {} }));
		const wide = await width(page);
		const answered = page.waitForResponse(ADD);
		await queue(page).click();
		await answered;
		// Long after the answer, and well inside the 10 s it waits.
		await page.waitForTimeout(2_000);
		await works(page, wide);
		await back(page, wide, 15_000);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	});
}

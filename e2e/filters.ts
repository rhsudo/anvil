// The queue's Filters sheet. Its selects are the design system's comboboxes, not native selects, so a test picks an
// option by its words; each helper opens the sheet, acts, and closes it so the queue behind is reachable again.
import { expect, type Locator, type Page } from '@playwright/test';

export async function inFilters(page: Page, act: (sheet: Locator) => Promise<void>) {
	await page.getByRole('button', { name: /^Filters/ }).click();
	const sheet = page.getByRole('dialog', { name: 'Filters' });
	await expect(sheet).toBeVisible();
	await act(sheet);
	await page.keyboard.press('Escape');
	await expect(sheet).toBeHidden();
}

/** Picks `option` (its words, as shown) in the filter `label`. */
export const pick = (page: Page, label: string, option: string) =>
	inFilters(page, async (sheet) => {
		await sheet.getByRole('combobox', { name: label, exact: true }).click();
		await sheet.getByRole('option', { name: option, exact: true }).click();
	});

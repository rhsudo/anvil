// The design system's selects are comboboxes, not native selects: a test opens one and clicks an option by its words.
import type { Page } from '@playwright/test';

/** Picks the option named `option` (its words, or a pattern) in the combobox `label`. */
export async function choose(page: Page, label: string, option: string | RegExp) {
	await page.getByRole('combobox', { name: label, exact: true }).click();
	await page.getByRole('option', typeof option === 'string' ? { name: option, exact: true } : { name: option }).click();
}

/** The combobox `label`, to check the option it shows. */
export const combobox = (page: Page, label: string) => page.getByRole('combobox', { name: label, exact: true });

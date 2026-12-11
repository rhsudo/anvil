// Notes, comments and prompts are Monaco editors, not textareas: a test types into one by its label.
import { expect, type Locator, type Page } from '@playwright/test';

/** The editor labelled `label` (its host is a group named after it). */
export const editor = (scope: Page | Locator, label: string) => scope.getByTestId('editor').and(scope.getByRole('group', { name: label, exact: true }));

/** Replaces the text of the editor `label` with `text`. */
export async function typeIn(page: Page, scope: Page | Locator, label: string, text: string) {
	await editor(scope, label).locator('.monaco-editor').click();
	// Monaco shows itself focused before its input takes keys: typed then, the text is lost (flaky in CI).
	await expect.poll(() => focusedEditor(page)).toBe(label);
	await page.keyboard.press('ControlOrMeta+a');
	await page.keyboard.insertText(text);
}

/** The label of the editor the keyboard is in, or '' (Monaco shows `.focused` before its input takes keys). */
export const focusedEditor = (page: Page) =>
	page.evaluate(() => document.activeElement?.closest('[data-testid="editor"]')?.getAttribute('aria-label') ?? '');

/** What the editor `label` shows (Monaco draws spaces as no-break spaces). */
export async function editorText(scope: Page | Locator, label: string) {
	return ((await editor(scope, label).locator('.view-lines').textContent()) ?? '').replaceAll(' ', ' ');
}

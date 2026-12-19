// "No AI on this page", judged alike by every Quiet mode spec: no Guide or Review tab, no button that starts an agent
// or a model, and no AI word in the page's visible text.
import { expect, type Page } from '@playwright/test';

export const AI_WORDS = /\b(AI|[Mm]odels?|pi|Claude)\b/;

/** The page, as it shows now, has no AI; `where` names it in a failure. */
export async function showsNoAi(page: Page, where: string) {
	await expect(page.getByRole('link', { name: /^(Guide|Review)\b/ })).toHaveCount(0);
	await expect(page.getByRole('button', { name: /^(Orchestrate|Brief|Brief all|Start with .*)$/ })).toHaveCount(0);
	const text = await page.locator('body').innerText();
	expect(text.match(AI_WORDS)?.[0], `${where} shows an AI word`).toBeUndefined();
}

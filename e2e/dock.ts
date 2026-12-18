import { expect, type Page } from '@playwright/test';

const seen = new Set<string>();

/** A session starts in the terminal dock; this follows its Expand link to the session's own page, with the dock
 *  folded so the page's terminal is the only one. It waits for a session it hasn't followed before: right after a
 *  start, the dock can still show the previous one. Returns the session's id. */
export async function toSessionPage(page: Page): Promise<string> {
	const dock = page.getByTestId('repo-side-panel');
	const expand = dock.getByRole('link', { name: 'Session page' });
	const id = async () => new URL((await expand.getAttribute('href')) ?? '', 'http://x').searchParams.get('id') ?? '';
	await expect.poll(async () => ((await expand.count()) ? !seen.has(await id()) : false)).toBe(true);
	const href = (await expand.getAttribute('href'))!;
	seen.add(await id());
	await dock.getByRole('button', { name: 'Collapse Console' }).click();
	await page.goto(href);
	return new URL(page.url()).searchParams.get('id')!;
}

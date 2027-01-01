// What pair.spec.ts and phone-pair.spec.ts share: a long answer (the fake pi's `replay-long`) that has to stay in view.
import { expect, type Locator, type Page } from '@playwright/test';
import { stubPair } from './phone.ts';

const list = (pane: Locator) => pane.getByTestId('transcript');
/** How far the conversation's end is below what shows of it. */
const below = (pane: Locator) => list(pane).evaluate((l) => l.scrollHeight - l.scrollTop - l.clientHeight);

/** The conversation shows its end, and still does once the layout has settled. */
export async function endInView(pane: Locator, what: string) {
	await pane.page().waitForTimeout(500);
	expect(await below(pane), `${what}: pixels hidden below`).toBeLessThan(2);
}

/** Asks for a long answer, twice: followed to its end, then with the reader scrolled up. */
export async function longAnswer(page: Page, pane: Locator, open: () => Promise<void>, ask: (text: string) => Promise<void>) {
	let state = 'IDLE';
	const sources = [0, 1, 2].map((i) => ({ url: `https://example.org/${i}`, title: `Page ${i}` }));
	await stubPair(page, () =>
		state === 'IDLE'
			? []
			: [
					{ id: 'r', role: 'PAIR_ROLE_READER', text: 'q', state: 'PAIR_TURN_STATE_DONE' },
					{ id: 'a', role: 'PAIR_ROLE_PAIR', text: 'a', state: `PAIR_TURN_STATE_${state}`, sources: state === 'DONE' ? sources : [] }
				]
	);
	await open();
	const turn = pane.getByTestId('turn').last();
	const jump = pane.getByRole('button', { name: 'Jump to the answer' });
	const finished = async () => {
		await expect(turn).toContainText('last** words', { timeout: 40_000 });
		await expect(turn).toHaveAttribute('data-state', 'done', { timeout: 20_000 });
		state = 'DONE';
		await expect(pane.getByTestId('pair-sources')).toBeVisible({ timeout: 20_000 });
	};

	state = 'RUNNING';
	await ask('Tell me replay-long');
	await finished();
	await expect(turn.getByTestId('answer').locator('strong').last()).toHaveText('last');
	await expect(turn.getByTestId('thinking')).toBeHidden();
	await endInView(pane, 'the answer with its sources');
	await expect(jump).toHaveCount(0);

	// The content shrinks, so the browser moves the list up, and grows again before the list hears of the scroll.
	await list(pane).evaluate(async (l) => {
		const frames = async () => {
			for (let i = 0; i < 3; i++) await new Promise(requestAnimationFrame);
		};
		const block = l.appendChild(document.createElement('li'));
		block.style.height = '600px';
		await frames();
		// Between two frames: the scroll is heard at the next one's start, before its sizes are.
		await new Promise((r) => setTimeout(r));
		block.style.height = '0px';
		void l.scrollTop;
		block.style.height = '300px';
		await frames();
	});
	await endInView(pane, 'content that shrank and grew');
	await list(pane).evaluate((l) => l.lastElementChild!.remove());

	// A block the reader opens stays where they look.
	const thinking = turn.locator('summary', { hasText: 'Thinking' });
	await thinking.click();
	await page.waitForTimeout(300);
	await expect(turn.getByTestId('thinking')).toBeVisible();
	await expect(thinking).toBeInViewport();
	await expect(jump).toBeVisible();

	// A reader who scrolled up keeps their place, and has a way back.
	state = 'RUNNING';
	await ask('And again replay-long');
	await expect(turn).toHaveAttribute('data-state', 'streaming', { timeout: 20_000 });
	await expect(turn.getByTestId('thinking')).toBeVisible({ timeout: 20_000 });
	// Sending went back to the end.
	await expect(jump).toHaveCount(0);
	// A wheel or a finger scrolls many times: one scroll alone is undone when a tool call lands before the list hears of it.
	await expect(async () => {
		await list(pane).evaluate((l) => (l.scrollTop = 0));
		await expect(jump).toBeVisible({ timeout: 200 });
	}).toPass({ timeout: 5000 });
	await finished();
	await page.waitForTimeout(500);
	expect(await list(pane).evaluate((l) => l.scrollTop), 'the reader kept their place').toBe(0);
	await jump.click();
	await endInView(pane, 'after the jump');
	await expect(jump).toHaveCount(0);
}

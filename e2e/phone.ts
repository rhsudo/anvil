// What the specs at phone size share (phone-inbox.spec.ts, phone-proposals.spec.ts): calls to Anvil, the frame's parts, and
// a computer's window to type to a session in.
import { expect, type Locator, type Page } from '@playwright/test';
import { streamsOverHttp } from './anvil.ts';
import { api, fake } from './goal.ts';

/** Calls Anvil; its answer. */
export async function ok(page: Page, method: string, data: object) {
	const r = await api(page, method, data);
	expect(r.ok(), `${method}: ${await r.text()}`).toBe(true);
	return (await r.json()) as Record<string, any>;
}

export const agents = (page: Page) => ok(page, 'SettingsService/UpdateSettings', { settings: { terminals: { claudeCommand: fake, piCommand: fake } } });
export const start = async (page: Page, cwd: string, session: object) => (await ok(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd, prompt: '', purpose: '', ...session })).session.id as string;

export const title = (page: Page) => page.locator('header').getByRole('heading', { level: 1 });
export const back = (page: Page) => page.getByRole('link', { name: 'Back', exact: true });

/** Pair's stream answers with these turns (as they are when it is asked), whichever the repository. */
export async function stubPair(page: Page, turns: () => { state: string }[]) {
	// As Connect frames a server stream: a flag, the length, the message.
	const frame = (flag: number, body: object) => {
		const json = Buffer.from(JSON.stringify(body));
		const head = Buffer.alloc(5);
		head.writeUInt8(flag, 0);
		head.writeUInt32BE(json.length, 1);
		return Buffer.concat([head, json]);
	};
	await streamsOverHttp(page);
	await page.route('**/anvil.v1.PairService/WatchPair', (r) => {
		const now = turns();
		const running = now.some((t) => t.state === 'PAIR_TURN_STATE_RUNNING');
		return r.fulfill({ contentType: 'application/connect+json', body: Buffer.concat([frame(0, { turns: now, running, error: '' }), frame(2, {})]) });
	});
}

/** Runs `what` with a computer's window: a terminal can be typed in there. */
export async function onComputer<T>(page: Page, what: () => Promise<T>): Promise<T> {
	const phone = page.viewportSize()!;
	await page.setViewportSize({ width: 1280, height: 720 });
	try {
		return await what();
	} finally {
		await page.setViewportSize(phone);
	}
}

/** The phone's keyboard, which no Playwright browser has: `covered` pixels of the window's end. It resizes only what is visible. */
export const keyboard = (page: Page, covered: number) =>
	page.evaluate((covered) => {
		const seen = window.visualViewport!;
		Object.defineProperty(seen, 'height', { configurable: true, get: () => window.innerHeight - covered });
		seen.dispatchEvent(new Event('resize'));
	}, covered);

/** With the keyboard up, a form's field and its button (when it has one) can both be brought into view above it. */
export async function above(page: Page, form: string, field: Locator, go?: Locator) {
	await field.focus();
	await keyboard(page, 300);
	// The sheet's slide.
	await page.waitForTimeout(350);
	const line = page.viewportSize()!.height - 300;
	for (const [what, at] of [['field', field], ['button', go]] as const) {
		if (!at) continue;
		await at.scrollIntoViewIfNeeded();
		const { y, height } = (await at.boundingBox())!;
		expect.soft(y, `${form}: its ${what} is under the top`).toBeGreaterThanOrEqual(0);
		// A tall text box: its first lines.
		expect.soft(y + Math.min(height, 96), `${form}: its ${what} is above the keyboard`).toBeLessThanOrEqual(line);
	}
	await keyboard(page, 0);
}

/** A small phone, a large one, and one on its side. */
const SIZES = [{ width: 375, height: 667 }, { width: 430, height: 932 }, { width: 844, height: 390 }];

/**
 * What breaks the phone's size rules on the page as it shows now, at each size: something tapped under 44 px (a link
 * inside a text may be), a page wider than the screen, or a field whose text is under 16 px, which an iPhone zooms in on.
 */
export async function fits(page: Page, screen: string) {
	const before = page.viewportSize()!;
	for (const size of SIZES) {
		await page.setViewportSize(size);
		// Sheets slide in and the layout settles before it is measured.
		await page.waitForTimeout(350);
		const { broken, tapped } = await page.evaluate(() => {
			const dialogs = [...document.querySelectorAll('dialog[open]')];
			const scope = dialogs.at(-1) ?? document.body;
			const shown = [...scope.querySelectorAll<HTMLElement>('*')].filter((e) => e.checkVisibility({ visibilityProperty: true, opacityProperty: true }));
			const name = (e: Element) => `${e.tagName.toLowerCase()} "${(e.getAttribute('aria-label') ?? e.textContent ?? '').trim().slice(0, 40)}"`;
			const broken: string[] = [];
			const targets = shown.filter((e) => e.matches('a[href], button, input, select, textarea, summary, [role=button], [role=switch], [role=checkbox], [role=radio]') && !e.matches('[type=checkbox]:disabled'));
			for (const e of targets) {
				const text = e.matches('a') && e.closest('p, li, td, pre');
				if (text && getComputedStyle(e).display === 'inline' && text.textContent!.trim() !== e.textContent!.trim()) continue;
				// A control in its label is tapped anywhere on it.
				const { width, height } = (e.closest('label') ?? e).getBoundingClientRect();
				if (width < 43.9 || height < 43.9) broken.push(`${name(e)} is ${Math.round(width)} by ${Math.round(height)}`);
			}
			for (const e of targets.filter((t) => t.matches('input:not([type=checkbox], [type=radio]), select, textarea'))) {
				const px = parseFloat(getComputedStyle(e).fontSize);
				if (px < 16) broken.push(`${name(e)} has ${px}px text`);
			}
			// The page, and what scrolls it: a table, a diagram, a bar of chips or a pager (PhonePager.svelte) may scroll by itself.
			if (document.documentElement.scrollWidth > innerWidth) broken.push(`the page is ${document.documentElement.scrollWidth} wide`);
			for (const e of shown) {
				if (e.clientHeight < 150 || e.scrollWidth <= e.clientWidth + 1 || e.closest('pre, table, [data-diagram]') || e.matches('[data-pager]')) continue;
				if (/auto|scroll/.test(getComputedStyle(e).overflowX)) broken.push(`${name(e)} scrolls sideways: ${e.scrollWidth} in ${e.clientWidth}`);
			}
			return { broken, tapped: targets.length };
		});
		expect.soft(broken, `${screen} at ${size.width} by ${size.height}`).toEqual([]);
		expect(tapped, `${screen} has something to tap`).toBeGreaterThan(0);
	}
	await page.setViewportSize(before);
}

// What the specs at phone size share (phone-inbox.spec.ts, phone-proposals.spec.ts): calls to Anvil, the frame's parts, and
// a computer's window to type to a session in.
import { expect, type Page } from '@playwright/test';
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

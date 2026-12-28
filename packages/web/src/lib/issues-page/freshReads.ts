// When the Issues page reads the board again by itself: the board has no stream of its own.
import { onReturn } from '../onReturn.ts';

const EVERY = 30_000;

/** Changes when a session starts, stops or leaves, and with nothing else of it. */
export const sessionMoves = (sessions: { id: string; running: boolean }[]) => sessions.map((s) => `${s.id} ${s.running}`).join('\n');

/**
 * One `read` at a time (it never rejects), and none by itself while the page is hidden: as the page comes back into view, and
 * every 30 seconds while it is. `again` asks for one after a change: at once, or after the read that runs, which may have
 * missed it. `own` is for the reader's own change: always a new read, and done once it is.
 */
export function freshReads(read: () => Promise<unknown>, page: NonNullable<Parameters<typeof onReturn>[1]> = window) {
	let running: Promise<unknown> | undefined;
	let wanted = false;
	const start = () => {
		wanted = false;
		running = read().then(() => {
			running = undefined;
			if (wanted) again();
		});
		return running;
	};
	const again = () => {
		if (running) wanted = true;
		else if (page.document.visibilityState === 'visible') void start();
	};
	const own = async () => {
		while (running) await running;
		await start();
	};
	const left = onReturn(again, page);
	const timer = setInterval(() => {
		if (!running) again();
	}, EVERY);
	const stop = () => {
		left();
		clearInterval(timer);
		wanted = false;
	};
	return { again, own, stop };
}

// The Overview's briefing, once for both layouts: the window it covers, its age, and writing or stopping it. Only when
// asked (invariant 6). The server decides what is stored and why a run ended; this only shows it.
import { goto } from '$app/navigation';
import { resolve } from '$app/paths';
import { ConnectError } from '@connectrpc/connect';
import { loadAi } from '#lib/ai.svelte.ts';
import { queue } from '#lib/api.ts';
import { assistant } from '#lib/mode.svelte.ts';
import { BriefingWindow, type OverviewBriefing } from '../../client/anvil/v1/queue_pb.ts';

const WINDOWS: { value: BriefingWindow; label: string; option: string }[] = [
	{ value: BriefingWindow.DAY, label: '24 hours', option: 'Last 24 hours' },
	{ value: BriefingWindow.THREE_DAYS, label: '3 days', option: 'Last 3 days' },
	{ value: BriefingWindow.WEEK, label: '7 days', option: 'Last 7 days' },
	{ value: BriefingWindow.SINCE_LAST, label: 'since last briefing', option: 'Since the last briefing' }
];
const FOLD_KEY = 'anvil-overview-briefing';

const rtf = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });
/** "3 days ago": the minute is enough. */
function ago(ms: number) {
	const min = Math.round(Math.max(0, ms) / 60_000);
	if (min < 60) return rtf.format(-min, 'minute');
	if (min < 48 * 60) return rtf.format(-Math.round(min / 60), 'hour');
	return rtf.format(-Math.round(min / (24 * 60)), 'day');
}

export class Briefing {
	readonly #from: () => OverviewBriefing | undefined;
	readonly #now: () => number;
	readonly options = WINDOWS.map((w) => ({ value: String(w.value), label: w.option }));

	readonly now = $derived.by(() => this.#from());
	readonly #written = $derived(Number(this.now?.writtenMs ?? 0n));
	readonly has = $derived(this.#written > 0);
	readonly running = $derived(!!this.now?.running);
	/** The reader's pick on this page, else the window the server last ran. */
	picked = $state<string>();
	readonly choice = $derived(this.picked ?? String(this.now?.chosen || BriefingWindow.DAY));
	/** What it covered and when it was written: "3 days · generated 2 hours ago". */
	readonly age = $derived.by(() => `${WINDOWS.find((w) => w.value === this.now?.window)?.label ?? ''} · generated ${ago(this.#now() - this.#written)}`);
	/** Older than its own window (since-last included: its window is written − from). */
	readonly stale = $derived.by(() => this.has && this.#now() - this.#written > this.#written - Number(this.now?.fromMs ?? 0n));
	/** Open by default; a fold is kept in the browser. */
	open = $state(localStorage.getItem(FOLD_KEY) !== 'closed');
	#error = $state('');
	readonly error = $derived(this.#error || this.now?.error || '');

	constructor(from: () => OverviewBriefing | undefined, now: () => number) {
		this.#from = from;
		this.#now = now;
		$effect(() => {
			if (assistant()) void loadAi();
		});
	}

	fold = (open: boolean) => {
		this.open = open;
		localStorage.setItem(FOLD_KEY, open ? 'open' : 'closed');
	};

	async #call(f: () => Promise<unknown>) {
		try {
			await f();
			this.#error = '';
		} catch (e) {
			this.#error = ConnectError.from(e).rawMessage;
		}
	}
	generate = () => this.#call(() => queue.briefOverview({ window: Number(this.choice) as BriefingWindow }));
	stop = () => this.#call(() => queue.cancelOverviewBriefing({}));

	/** The server links Anvil's references to app paths (in a new tab, as every rendered link): open them here instead. */
	inPlace = (e: MouseEvent) => {
		const href = (e.target as Element | null)?.closest('a')?.getAttribute('href') ?? '';
		if (!href.startsWith('/') || href.startsWith('//')) return;
		e.preventDefault();
		// eslint-disable-next-line svelte/no-navigation-without-resolve -- the server's app path, under the app's base
		void goto(`${resolve('/').replace(/\/$/, '')}${href}`);
	};
}

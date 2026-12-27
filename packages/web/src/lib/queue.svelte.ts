// The queue as the server last sent it, plus the optimistic actions still in flight. One Watch stream per page.
import { queue } from './api.ts';
import { startOptimistic, type Expectation, type Pending } from './optimistic.ts';
import type { PullRequest, QueueRow, QueueSnapshot } from '../client/anvil/v1/queue_pb.ts';

export const store = $state({
	snapshot: undefined as QueueSnapshot | undefined,
	streamError: '',
	pending: [] as Pending[]
});

/** Reads the Watch stream until `signal` aborts, reconnecting after a failure. */
export async function watchQueue(signal: AbortSignal) {
	while (!signal.aborted) {
		try {
			for await (const r of queue.watch({}, { signal })) {
				store.streamError = '';
				store.snapshot = r.snapshot;
				if (r.snapshot) for (const p of store.pending) p.send(r.snapshot);
			}
		} catch (e) {
			if (signal.aborted) return;
			store.streamError = (e as Error).message;
			await new Promise((resolve) => setTimeout(resolve, 2000));
		}
	}
}

/** Runs an action optimistically: the row shows `expect` until the server confirms or refuses it. */
export function act(expect: Expectation, call: () => Promise<unknown>) {
	const p = startOptimistic(
		expect,
		call,
		(next) => (store.pending = store.pending.map((x) => (x.id === next.id ? next : x))),
		(id) => (store.pending = store.pending.filter((x) => x.id !== id))
	);
	store.pending = [...store.pending, p];
}

/** The snooze choices for one PR: "Until checks finish" is for the reader's own. */
export const snoozePresets = async (m: PullRequest, login: string) => (await queue.snoozePresets({ own: m.author.toLowerCase() === login.toLowerCase() })).presets;

/** Snoozes a PR until a time (epoch ms, 0 for none) or an event. */
export const snooze = (url: string, until: bigint, on: string[]) => act({ url, field: 'snoozed', value: true }, () => queue.snooze({ urls: [url], until, on }));

function expected(url: string, field: Expectation['field']): boolean | undefined {
	const p = store.pending.findLast((x) => x.expect.url === url && x.expect.field === field && x.state !== 'failed');
	return p?.expect.value;
}

/** A PR with a mute or snooze in flight, which every list hides until the server answers. */
export function hidden(url: string): boolean {
	return expected(url, 'muted') === true || expected(url, 'snoozed') === true;
}

/** The rows to show: the server's rows with in-flight stars applied and in-flight mutes and snoozes hidden. */
export function visibleRows(s: QueueSnapshot | undefined): { row: QueueRow; starred: boolean }[] {
	return (s?.rows ?? [])
		.filter((r) => !hidden(r.member?.url ?? ''))
		.map((row) => ({ row, starred: expected(row.member?.url ?? '', 'starred') ?? row.starred }));
}

export const failures = () => store.pending.filter((p) => p.state === 'failed');

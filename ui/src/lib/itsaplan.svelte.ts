// itsaplan, as every page sees it: whether the reader is signed in (the sidebar shows its section only then), and a
// way for a page to refetch when what it shows changed in itsaplan (WatchItsaplan: the server polls itsaplan's change
// markers).
import { Code, ConnectError } from '@connectrpc/connect';
import { itsaplan as api } from './api.ts';
import type { ItsaplanStatus } from '../client/anvil/v1/itsaplan_pb.ts';

export const itsaplan = $state<{ status: ItsaplanStatus | undefined }>({ status: undefined });

export async function loadItsaplan() {
	try {
		itsaplan.status = (await api.getStatus({})).status;
	} catch {
		itsaplan.status = undefined;
	}
}

/** Calls `changed` each time one of `scopes` changes in itsaplan, until `signal` aborts; a dropped watch starts again. */
export async function watchItsaplan(scopes: string[], changed: () => void, signal: AbortSignal) {
	while (!signal.aborted && scopes.length) {
		try {
			for await (const c of api.watchItsaplan({ scopes }, { signal })) if (c.changed.length) changed();
		} catch (e) {
			// Signed out, or scopes itsaplan won't take: asking again won't help.
			const code = ConnectError.from(e).code;
			if (signal.aborted || code === Code.FailedPrecondition || code === Code.InvalidArgument) return;
		}
		await new Promise((r) => setTimeout(r, 3000));
	}
}

/** A call's failure in itsaplan's words. */
export const reason = (e: unknown) => ConnectError.from(e).rawMessage;

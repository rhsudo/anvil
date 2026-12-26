// Browser access as the server last said it: this Anvil's name is in every title, the rest in Settings.
import { access } from './api.ts';
import type { Access } from '../client/anvil/v1/access_pb.ts';

export const browserAccess = $state<{ now?: Access }>({});

/** Runs one call, keeps what it answers, and throws what it refuses. */
export async function accessCall(call: Promise<{ access?: Access }>) {
	browserAccess.now = (await call).access;
}
export const loadAccess = () => accessCall(access.getAccess({}));

/** Keeps it current until `signal` aborts, reconnecting after a failure: a Tailscale set-up runs on the server. */
export async function watchAccess(signal: AbortSignal) {
	while (!signal.aborted) {
		try {
			for await (const said of access.watchAccess({}, { signal })) browserAccess.now = said.access;
		} catch {
			// Settings says what its own calls answer; this one is only tried again.
		}
		if (!signal.aborted) await new Promise((resolve) => setTimeout(resolve, 2000));
	}
}

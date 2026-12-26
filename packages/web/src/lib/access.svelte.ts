// Browser access as the server last said it: this Anvil's name is in every title, the rest in Settings.
import { access } from './api.ts';
import type { Access } from '../client/anvil/v1/access_pb.ts';

export const browserAccess = $state<{ now?: Access }>({});

/** Runs one call, keeps what it answers, and throws what it refuses. */
export async function accessCall(call: Promise<{ access?: Access }>) {
	browserAccess.now = (await call).access;
}
export const loadAccess = () => accessCall(access.getAccess({}));

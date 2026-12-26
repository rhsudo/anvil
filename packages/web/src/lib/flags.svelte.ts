// The feature flags as the server last sent them: the terminals stream pushes them to every window. Read one with
// flagOn(), only at a doorway (docs/adding-a-group.md, Feature flags; source-guards.test.ts lists the files).
import type { Flag, FlagState } from '../client/anvil/v1/settings_pb.ts';

export const flags = $state({ list: [] as FlagState[] });

/** Sets the store from the server's word. */
export function applyFlags(list: FlagState[]) {
	flags.list = list;
}

/** Whether a flag is on; false until the server has said, so what it hides never flashes on load. */
export const flagOn = (flag: Flag) => flags.list.some((f) => f.flag === flag && f.on);

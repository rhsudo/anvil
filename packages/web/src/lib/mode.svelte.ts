// Quiet or Assistant mode, as the server last said (it keeps the mode; the terminals stream pushes it to every
// window). Every AI surface reads assistant(): until the server has said, AI stays hidden, so a quiet reader never
// sees it flash on load.
import { settings } from './api.ts';
import { Mode } from '../client/anvil/v1/settings_pb.ts';

export const mode = $state({ known: false, quiet: false });

/** Sets the store from the server's word; an unspecified mode leaves it as it was. */
export function applyMode(m: Mode) {
	if (m === Mode.UNSPECIFIED) return;
	mode.known = true;
	mode.quiet = m === Mode.QUIET;
}

/** AI shows: the server said Assistant mode. */
export const assistant = () => mode.known && !mode.quiet;

/** Switches the server's mode (its effects, pausing and stopping, are the server's) and shows its answer. */
export async function setMode(quiet: boolean) {
	const r = await settings.setMode({ mode: quiet ? Mode.QUIET : Mode.ASSISTANT });
	if (r.settings) applyMode(r.settings.mode);
}

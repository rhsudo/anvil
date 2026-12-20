// Assistant, Pair or Quiet mode, as the server last said (it keeps the mode; the terminals stream pushes it to every
// window). Every non-Pair AI surface reads assistant(): until the server has said, AI stays hidden, so a reader never
// sees it flash on load. Pair surfaces use pairAvailable(), hidden only in Quiet mode.
import { settings } from './api.ts';
import { Mode } from '../client/anvil/v1/settings_pb.ts';

export const mode = $state({ known: false, current: Mode.UNSPECIFIED });

/** Sets the store from the server's word; an unspecified mode leaves it as it was. */
export function applyMode(m: Mode) {
	if (m === Mode.UNSPECIFIED) return;
	mode.known = true;
	mode.current = m;
}

/** Non-Pair AI shows: the server said Assistant mode. Pair and Quiet hide every non-Pair AI surface. */
export const assistant = () => mode.known && mode.current === Mode.ASSISTANT;

/** Pair shows: Assistant or Pair mode; hidden in Quiet mode and until the server has answered. */
export const pairAvailable = () => {
	if (!mode.known) return false;
	switch (mode.current) {
		case Mode.ASSISTANT:
		case Mode.PAIR:
			return true;
		case Mode.QUIET:
		case Mode.UNSPECIFIED:
			return false;
	}
};

/** Switches the server's mode (its effects, pausing and stopping, are the server's) and shows its answer. */
export async function setMode(to: Mode) {
	const r = await settings.setMode({ mode: to });
	if (r.settings) applyMode(r.settings.mode);
}

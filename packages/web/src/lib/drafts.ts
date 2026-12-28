// What the reader typed and hasn't sent, kept on this device until it is: a page left, reloaded or thrown away by a phone
// has it again.
const KEY = 'anvil.draft.';

export const draftFor = (name: string) => globalThis.localStorage?.getItem(KEY + name) ?? '';

export function keepDraft(name: string, text: string) {
	// A full storage loses the copy, never the typing.
	try {
		if (text) localStorage.setItem(KEY + name, text);
		else localStorage.removeItem(KEY + name);
	} catch (e) {
		console.error(`keeping what was typed (${name})`, e);
	}
}

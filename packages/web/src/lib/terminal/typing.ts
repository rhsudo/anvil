// Typing from a phone's keyboard into a terminal, live. The keyboard edits a hidden text box: a letter, a delete, a
// dictated phrase said again. Each edit becomes what the program is sent: delete back to where the two texts part, then
// type the rest.

const graphemes = new Intl.Segmenter();
/** What one Backspace takes away: a whole character in Claude Code and pi, one code point in a shell. */
const units = (text: string, shell: boolean) => (shell ? [...text] : Array.from(graphemes.segment(text), (g) => g.segment));

/** How `from` becomes `to`: that many deletes from its end, then `text`. */
export function edit(from: string, to: string, shell: boolean): { deletes: number; text: string } {
	const a = units(from, shell);
	const b = units(to, shell);
	let same = 0;
	while (same < a.length && same < b.length && a[same] === b[same]) same++;
	return { deletes: a.length - same, text: b.slice(same).join('') };
}

/** `text` as one paste, for a program that asked to be told (`bracketed`). It can't end the paste itself. */
export function paste(text: string, bracketed: boolean): string {
	const plain = text.replaceAll('\x1b', '').replace(/\r?\n/g, '\r');
	return bracketed ? `\x1b[200~${plain}\x1b[201~` : plain;
}

/** What the program is sent for an edit; several lines at once are a paste, or each would be sent as it ends. */
export const bytesOf = ({ deletes, text }: ReturnType<typeof edit>, bracketed: boolean) => '\x7f'.repeat(deletes) + (text.length > 1 && text.includes('\n') ? paste(text, bracketed) : text);

/** `letter` with Ctrl held; one that has no such key stays itself. */
export function withCtrl(letter: string): string {
	const code = letter.toUpperCase().charCodeAt(0);
	if (letter === ' ') return '\0';
	return code >= 64 && code < 96 ? String.fromCharCode(code & 31) : letter;
}

/** The keys a phone's keyboard lacks: what is written on each, its name, and what it sends. */
export const KEYS = [
	{ label: 'Esc', name: 'Escape', bytes: '\x1b' },
	{ label: '^C', name: 'Ctrl-C', bytes: '\x03' },
	{ label: 'Tab', name: 'Tab', bytes: '\t' },
	{ label: '⇧Tab', name: 'Shift-Tab', bytes: '\x1b[Z' },
	{ label: '←', name: 'Left', bytes: '\x1b[D' },
	{ label: '↑', name: 'Up', bytes: '\x1b[A' },
	{ label: '↓', name: 'Down', bytes: '\x1b[B' },
	{ label: '→', name: 'Right', bytes: '\x1b[C' },
	{ label: '⏎', name: 'Enter', bytes: '\r' },
	// As Shift+Enter on a computer.
	{ label: 'New line', name: 'New line', bytes: '\x1b\r' }
] as const;

/** A keyboard's own key among them, for a phone or a small window with one. */
export function keyOf(e: { key: string; shiftKey: boolean; ctrlKey: boolean; altKey: boolean; metaKey: boolean }): string | undefined {
	if (e.altKey || e.metaKey) return;
	if (e.ctrlKey) return e.key.length === 1 ? withCtrl(e.key) : undefined;
	const name = { Tab: e.shiftKey ? 'Shift-Tab' : 'Tab', Enter: e.shiftKey ? 'New line' : 'Enter' }[e.key] ?? e.key.replace('Arrow', '');
	return KEYS.find((k) => k.name === name)?.bytes;
}

// A paste's brackets, a key of more than one byte, a control character.
// eslint-disable-next-line no-control-regex
const NOT_TEXT = /(\x1b\[20[01]~|\x1b\[[A-Z]|\x1b\r|[\0-\x1f\x7f])/;

/** What the program was sent, as the reader typed it: `reflect ⏎`. A delete takes back what is still in it. */
export function unsent(inputs: string[], shell: boolean): string {
	const typed: { text: string; key?: boolean }[] = [];
	for (const input of inputs) {
		for (const [i, part] of input.split(NOT_TEXT).entries()) {
			const last = typed.at(-1);
			if (i % 2 === 0) typed.push(...units(part, shell).map((text) => ({ text })));
			else if (part === '\x7f' && last && !last.key) typed.pop();
			else if (!part.startsWith('\x1b[20')) typed.push({ key: true, text: part === '\x7f' ? '⌫' : (KEYS.find((k) => k.bytes === part)?.label ?? `^${String.fromCharCode(part.charCodeAt(0) + 64)}`) });
		}
	}
	return typed.map(({ text, key }, i) => (i && (key || typed[i - 1].key) ? ' ' : '') + text).join('');
}

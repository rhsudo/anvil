// The links in a terminal's text, for the terminal and for Select text's sheet.

/** What a link may hold: not what stands around one, a box's lines included. */
const PART = String.raw`[^\s<>"'${'`'}|│┃{}\\^]+`;
const LINK = new RegExp(`https?://${PART}`, 'gi');
/** A next row that may go on with a link: indented or not, and no link of its own. */
const NEXT = new RegExp(String.raw`\n[^\S\n]*(?!https?://)(${PART})`, 'iy');
const PAIRS: Record<string, string> = { ')': '(', ']': '[' };

/** Without the sentence's punctuation, and the bracket or Markdown a link stands in. */
function trimmed(url: string): string {
	const last = url.at(-1)!;
	const open = PAIRS[last];
	const around = open ? url.split(last).length > url.split(open).length : /[.,;:!?*]/.test(last);
	return around ? trimmed(url.slice(0, -1)) : url;
}

/** How many columns are blank after the row whose text ends at `end`, a line break: only the terminal knows how wide its letters are. */
export type Blank = (end: number) => number;

export type Link = { start: number; end: number; url: string };

/**
 * The links in `text`, a terminal's. One broken over rows is one link: the terminal's own
 * breaks are lost when Anvil draws its screen again, and an agent's CLI breaks its lines itself, some columns early. So
 * a link that reaches the edge goes on; near it, only with what a plain word doesn't have.
 */
export function linksIn(text: string, blank: Blank): Link[] {
	const links: Link[] = [];
	for (const { 0: first, index: start } of text.matchAll(LINK)) {
		// A link in the last one's address, on its next row.
		if (start < (links.at(-1)?.end ?? 0)) continue;
		let [url, end] = [first, start + first.length];
		for (;;) {
			NEXT.lastIndex = end;
			const next = NEXT.exec(text);
			if (!next) break;
			const room = blank(end);
			if (room > 4 || !(room ? /[\d/?=&%#]|\w[-_]\w/ : /[a-z\d]/i).test(next[1])) break;
			url += next[1];
			end = NEXT.lastIndex;
		}
		const clean = trimmed(url);
		if (URL.canParse(clean)) links.push({ start, end: end - (url.length - clean.length), url: clean });
	}
	return links;
}

export type Piece = { text: string; url?: string; held?: boolean };

/** `text` cut at its links, and around the word or link at `at`: an empty piece where there is none. */
export function pieces(text: string, blank: Blank, at?: number): Piece[] {
	const all: Piece[] = [];
	const add = (start: number, end: number, url?: string) => {
		const held = at !== undefined && start <= at && (at < end || end === text.length);
		if (url) return void all.push({ text: text.slice(start, end), url, ...(held && { held }) });
		// A word ends where a double click's does in xterm.
		const from = held ? start + /[^\s()[\]{}',"`]*$/.exec(text.slice(start, at))!.index : end;
		const to = held ? at + /^[^\s()[\]{}',"`]*/.exec(text.slice(at, end))![0].length : end;
		if (from > start) all.push({ text: text.slice(start, from) });
		if (held) all.push({ text: text.slice(from, to), held });
		if (end > to) all.push({ text: text.slice(to, end) });
	};
	let done = 0;
	for (const { start, end, url } of linksIn(text, blank)) {
		add(done, start);
		add(start, end, url);
		done = end;
	}
	// A link that ends the text is what is held at its end.
	if (done < text.length || !all.length) add(done, text.length);
	return all;
}

/** An `<a>` for `url`: in this page (`here`, its origin) when it leads to this Anvil, there or at its `address`; else in a new tab. */
export function anchor(url: string, here: string, address = ''): { href: string; target?: string; rel?: string } {
	const { href, origin, pathname, search, hash } = new URL(url);
	const ours = origin === here || (URL.canParse(address) && origin === new URL(address).origin);
	return ours ? { href: here + pathname + search + hash } : { href, target: '_blank', rel: 'noreferrer' };
}

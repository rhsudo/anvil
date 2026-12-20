// Splits a Pair answer's plain text into text and typed citation segments, using the answer's PairLink list. Mirrors
// the server's link extraction (code fences and inline code are not links; Markdown links keep their label; bare URLs
// are trimmed of trailing punctuation and unbalanced parentheses), so a URL the server did not cite stays plain text.
import type { PairLink } from '../client/anvil/v1/pair_pb.ts';

export type AnswerSegment =
	| { kind: 'text'; text: string }
	| { kind: 'link'; url: string; label: string; fetched: boolean; sourceIndex: number };

type LinkLike = Pick<PairLink, 'url' | 'fetched' | 'sourceIndex'>;

const BARE_URL = /https?:\/\/[^\s<>"'`]+/g;

function normalizeUrl(input: string): string | undefined {
	let trimmed = input.trim();
	while (trimmed.endsWith('#')) trimmed = trimmed.slice(0, -1);
	if (!trimmed) return undefined;
	let url: URL;
	try {
		url = new URL(trimmed);
	} catch {
		return undefined;
	}
	if (url.protocol === 'http:') url.protocol = 'https:';
	url.hash = '';
	if (url.pathname.endsWith('/')) url.pathname = url.pathname.slice(0, -1);
	url.searchParams.delete('ref_src');
	url.searchParams.delete('_sm_au_');
	let out = url.toString();
	if (out.endsWith('/')) out = out.slice(0, -1);
	return out;
}

function trimUrlTail(url: string): string {
	let end = url.length;
	while (end > 0) {
		const c = url[end - 1];
		const head = url.slice(0, end);
		const unbalanced = c === ')' && head.split(')').length > head.split('(').length;
		if ('.,;:!?'.includes(c) || unbalanced) end -= 1;
		else break;
	}
	return url.slice(0, end);
}

function finishAfterDest(segment: string, pos: number): number | undefined {
	const len = segment.length;
	let k = pos;
	while (k < len && /\s/.test(segment[k])) k += 1;
	if (k < len && (segment[k] === '"' || segment[k] === "'")) {
		const quote = segment[k];
		k += 1;
		while (k < len && segment[k] !== quote) k += 1;
		if (k >= len) return undefined;
		k += 1;
		while (k < len && /\s/.test(segment[k])) k += 1;
	}
	return k < len && segment[k] === ')' ? k + 1 : undefined;
}

type MarkdownLink = { start: number; end: number; url: string; label: string };

function markdownLinks(segment: string): MarkdownLink[] {
	const out: MarkdownLink[] = [];
	let i = 0;
	while (i < segment.length) {
		if (segment[i] !== '[') {
			i += 1;
			continue;
		}
		const closeRel = segment.slice(i + 1).indexOf('](');
		if (closeRel < 0) {
			i += 1;
			continue;
		}
		const label = segment.slice(i + 1, i + 1 + closeRel);
		let j = i + 1 + closeRel + 2;
		while (j < segment.length && /\s/.test(segment[j])) j += 1;
		if (j < segment.length && segment[j] === '<') {
			const contentStart = j + 1;
			const gtRel = segment.slice(contentStart).indexOf('>');
			if (gtRel < 0) {
				i += 1;
				continue;
			}
			const end = finishAfterDest(segment, contentStart + gtRel + 1);
			if (end === undefined) {
				i += 1;
				continue;
			}
			out.push({
				start: i,
				end,
				url: trimUrlTail(segment.slice(contentStart, contentStart + gtRel)),
				label
			});
			i = end;
			continue;
		}
		const start = j;
		let depth = 0;
		let destEnd = -1;
		let linkEnd = -1;
		let k = j;
		while (k < segment.length) {
			const c = segment[k];
			if (c === '\\') {
				k += 2;
				continue;
			}
			if (/\s/.test(c) && depth === 0) {
				destEnd = k;
				break;
			}
			if (c === '(') depth += 1;
			else if (c === ')') {
				if (depth === 0) {
					destEnd = k;
					linkEnd = k + 1;
					break;
				}
				depth -= 1;
			}
			k += 1;
		}
		if (destEnd < 0) {
			i += 1;
			continue;
		}
		const url = segment.slice(start, destEnd);
		let end: number;
		if (linkEnd >= 0) end = linkEnd;
		else {
			const after = finishAfterDest(segment, destEnd);
			if (after === undefined) {
				i += 1;
				continue;
			}
			end = after;
		}
		out.push({ start: i, end, url: trimUrlTail(url), label });
		i = end;
	}
	return out;
}

/** Prose runs of `text` outside fenced code blocks and inline code spans. */
function proseSegments(text: string): { start: number; end: number }[] {
	const out: { start: number; end: number }[] = [];
	let fence: { ch: string; len: number } | undefined;
	let pos = 0;
	while (pos < text.length) {
		const nl = text.indexOf('\n', pos);
		const lineEnd = nl < 0 ? text.length : nl + 1;
		const line = text.slice(pos, lineEnd);
		const trimmed = line.trimStart();
		let prefix = '';
		for (const c of trimmed) {
			if (c === '`' || c === '~') prefix += c;
			else break;
		}
		if (fence) {
			const open = fence;
			if (prefix.length >= open.len && [...prefix].every((c) => c === open.ch)) fence = undefined;
			pos = lineEnd;
			continue;
		}
		if (prefix.length >= 3 && [...prefix].every((c) => c === '`' || c === '~')) {
			fence = { ch: prefix[0], len: prefix.length };
			pos = lineEnd;
			continue;
		}
		let i = 0;
		let segmentStart = 0;
		while (i < line.length) {
			if (line[i] === '`') {
				let run = 0;
				while (i + run < line.length && line[i + run] === '`') run += 1;
				if (segmentStart < i) out.push({ start: pos + segmentStart, end: pos + i });
				const searchFrom = i + run;
				const closing = line.indexOf('`'.repeat(run), searchFrom);
				i = closing >= 0 ? closing + run : line.length;
				segmentStart = i;
				continue;
			}
			i += 1;
		}
		if (segmentStart < line.length) out.push({ start: pos + segmentStart, end: pos + line.length });
		pos = lineEnd;
	}
	return out;
}

/** Splits a Pair answer's text into text runs and links, looking up each found URL in the turn's typed links. */
export function answerSegments(text: string, links: readonly LinkLike[]): AnswerSegment[] {
	const byKey = new Map<string, LinkLike>();
	for (const link of links) {
		const key = normalizeUrl(link.url) ?? link.url.trim();
		if (!byKey.has(key)) byKey.set(key, link);
	}
	const segments: AnswerSegment[] = [];
	const pushText = (s: string) => {
		if (!s) return;
		const last = segments[segments.length - 1];
		if (last && last.kind === 'text') last.text += s;
		else segments.push({ kind: 'text', text: s });
	};
	const pushLink = (rawUrl: string, label: string): boolean => {
		const key = normalizeUrl(rawUrl) ?? rawUrl.trim();
		const found = byKey.get(key);
		if (!found) return false;
		segments.push({ kind: 'link', url: found.url, label, fetched: found.fetched, sourceIndex: found.sourceIndex });
		return true;
	};
	let cursor = 0;
	for (const seg of proseSegments(text)) {
		pushText(text.slice(cursor, seg.start));
		const segment = text.slice(seg.start, seg.end);
		const md = markdownLinks(segment);
		const occupied = md.map((m) => ({ start: m.start, end: m.end }));
		type Item = { start: number; end: number; url: string; label: string };
		const items: Item[] = md.map((m) => ({ start: m.start, end: m.end, url: m.url, label: m.label }));
		BARE_URL.lastIndex = 0;
		let match: RegExpExecArray | null;
		while ((match = BARE_URL.exec(segment)) !== null) {
			if (occupied.some((o) => match!.index >= o.start && match!.index < o.end)) continue;
			const trimmed = trimUrlTail(match[0]).trim();
			const key = normalizeUrl(trimmed);
			if (!key) continue;
			if (byKey.has(key)) {
				items.push({ start: match.index, end: match.index + trimmed.length, url: trimmed, label: trimmed });
			}
		}
		items.sort((a, b) => a.start - b.start);
		let local = 0;
		for (const item of items) {
			if (item.start < local) continue;
			pushText(segment.slice(local, item.start));
			if (!pushLink(item.url, item.label)) pushText(segment.slice(item.start, item.end));
			local = item.end;
		}
		pushText(segment.slice(local));
		cursor = seg.end;
	}
	pushText(text.slice(cursor));
	return segments;
}


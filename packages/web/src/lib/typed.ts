// What the reader is typing on a pull request and has not added, sent or discarded: kept in this browser, by pull request and
// by what it is, from the first letter on. A phone may drop a page it locked with, so it is not the tab's storage. Never logged.
import type { ReviewDraft } from '../client/anvil/v1/pr_pb.ts';
import type { Composer } from './comments.svelte.ts';
import type { PrRef } from './review.svelte.ts';

/** `shut`: the reader closed it, so it waits to be opened again. */
export type Kept = Composer & { shut?: boolean };

const key = ({ owner, repo, index, local }: PrRef) => `anvil.unsent.${JSON.stringify([owner, repo, index, local?.path, local?.mode, local?.base])}`;

/** The review's own text. */
export const OVERALL = 'overall';
/** What a text is: an edit, a reply, or a comment on the line it was begun on, however many it covers since. An edit whose
 * draft is gone keeps a place of its own: another text may be waiting on its line or its thread. */
export const placeOf = (c: Composer) => (c.draft ? `edit:${c.draft}` : c.gone ? `gone:${c.gone}` : c.replyTo ? `reply:${c.replyTo}` : `comment:${c.side}:${c.begun ?? c.line}:${c.path}`);

/** The texts kept for a pull request, by place; the one typed in last is last. */
export function typedIn(pr: PrRef, storage: Storage = localStorage): Record<string, Kept> {
	try {
		return (JSON.parse(storage.getItem(key(pr)) ?? '{}') ?? {}) as Record<string, Kept>;
	} catch {
		return {};
	}
}

/** Keeps the text of a place; without one, or a blank one, forgets it. */
export function keep(pr: PrRef, place: string, text?: Kept, storage: Storage = localStorage) {
	const texts = typedIn(pr, storage);
	delete texts[place];
	if (text?.body.trim()) texts[place] = text;
	// A full or blocked storage never stops the typing.
	try {
		if (Object.keys(texts).length) storage.setItem(key(pr), JSON.stringify(texts));
		else storage.removeItem(key(pr));
	} catch (e) {
		console.error('Text being typed could not be kept in this browser:', (e as Error).name);
	}
}

/**
 * The open comment once the drafts were read again. Only an edit can change: its draft was changed on another device, so it
 * takes that text, or, typed in here, shows it beside its own (`elsewhere`); or its draft is gone, sent or deleted, so it
 * closes, or, typed in here, becomes a new comment (`gone`).
 */
export function settled(c: Composer, drafts: Pick<ReviewDraft, 'id' | 'body' | 'line' | 'startLine'>[]): Composer | undefined {
	if (!c.draft) return c;
	const now = drafts.find((d) => d.id === c.draft);
	const typed = c.body !== c.was;
	if (!now) return typed ? { ...c, draft: undefined, was: undefined, elsewhere: undefined, gone: c.draft } : undefined;
	if (now.body === (c.elsewhere ?? c.was)) return c;
	if (now.body === c.was) return { ...c, elsewhere: undefined };
	if (typed && now.body !== c.body) return { ...c, elsewhere: now.body };
	return { ...c, body: now.body, was: now.body, line: now.line, startLine: now.startLine, elsewhere: undefined };
}

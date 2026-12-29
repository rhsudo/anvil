// The open PR's review threads and the reader's drafts, as the server last answered (G10). Every write answers with
// the threads read again, so this is a projection of Forgejo's state plus SQLite's drafts; the page decides nothing.
import { ConnectError } from '@connectrpc/connect';
import { pr } from './api.ts';
import { lineText } from './here.ts';
import type { ReviewDraft, ReviewThread, ReviewThreads } from '../client/anvil/v1/pr_pb.ts';
import { unfold, type PrRef } from './review.svelte.ts';
import { OVERALL, keep, placeOf, settled, typedIn, type Kept } from './typed.ts';

/** A line on one side of a file: `before` (the old file) or `after`. */
export interface Spot {
	path: string;
	side: string;
	line: number;
}
/** The open composer: a new comment on a line, a reply to a thread, or a draft being edited. */
export interface Composer extends Spot {
	replyTo?: string;
	draft?: string;
	/** The first line, when it covers several: they end at `line`. */
	startLine?: number;
	/** The head it was begun on: its lines are that commit's. */
	headSha?: string;
	/** Its lines' code, for a composer that covers them (a phone's sheet). */
	quote?: string;
	body: string;
	/** The line it was begun on: it stays the same comment as it is widened. */
	begun?: number;
	/** An edit: the draft's text as it was opened. */
	was?: string;
	/** An edit typed in here: the text its draft was given on another device since. */
	elsewhere?: string;
	/** The draft it was an edit of, sent or deleted since: it is a new comment now. */
	gone?: string;
}

export const comments = $state<{
	ref?: PrRef;
	data?: ReviewThreads;
	composer?: Composer;
	/** Texts typed and closed, not added, sent or discarded: each can be opened again. */
	unfinished: Kept[];
	busy: boolean;
	/** A text is on its way: until the answer it can't be changed, or what was typed meanwhile would be in neither place. */
	sending: boolean;
	error: string;
	/** The list of threads whose line left the diff is open (Changes' header). */
	showOutdated: boolean;
	/** The local draft posted to the inbox last: where it was, its thread, and the session tagged (none: empty). */
	posted?: Spot & { threadId: string; sessionId: string };
}>({ unfinished: [], busy: false, sending: false, error: '', showOutdated: false });

// Local reviews all have owner '', repo '' and index 0: their worktree and mode tell them apart.
export const same = (a?: PrRef, b?: PrRef) =>
	!!a && !!b && a.owner === b.owner && a.repo === b.repo && a.index === b.index && JSON.stringify(a.local) === JSON.stringify(b.local);
export const at = (s: Spot) => (t: Spot) => t.path === s.path && t.side === s.side && t.line === s.line;

/** Counts the requests made and answered: threads asked for before a write are older than its answer. */
let requests = 0;
/** Runs a request for the open PR; its answer replaces the threads. A failure stays on screen, and the drafts stay. */
async function run<T extends { threads?: ReviewThreads }>(call: (ref: PrRef) => Promise<T>): Promise<T | undefined> {
	const ref = comments.ref;
	if (!ref) return;
	requests++;
	comments.busy = true;
	comments.error = '';
	try {
		const r = await call(ref);
		if (same(ref, comments.ref) && r.threads) take(r.threads);
		return r;
	} catch (e) {
		if (same(ref, comments.ref)) comments.error = ConnectError.from(e).rawMessage;
	} finally {
		requests++;
		if (same(ref, comments.ref)) comments.busy = false;
	}
}

/** The threads and drafts as the server has them now. */
function take(threads: ReviewThreads) {
	comments.data = threads;
	settle();
}

/** `run`, for a text the reader wrote. */
async function send<T extends { threads?: ReviewThreads }>(call: (ref: PrRef) => Promise<T>): Promise<T | undefined> {
	comments.sending = true;
	try {
		return await run(call);
	} finally {
		comments.sending = false;
	}
}

/** Reads a PR's threads; opening another PR, takes back what was being typed on it. */
export function loadThreads(ref: PrRef) {
	if (!same(ref, comments.ref)) {
		const composer = Object.entries(typedIn(ref)).findLast(([place, c]) => place !== OVERALL && !c.shut)?.[1];
		Object.assign(comments, { ref, data: undefined, composer, error: '', posted: undefined });
		// A file marked Viewed starts folded, with the text inside.
		if (composer) unfold(composer.path);
		list();
	}
	return run((pr_) => pr.getThreads({ pr: pr_ }));
}

/** The reader is back: the threads and drafts again, quietly. A failure changes nothing on the page. */
export async function rereadThreads() {
	const [ref, before] = [comments.ref, requests];
	if (!ref || comments.busy) return;
	const threads = (await pr.getThreads({ pr: ref }).catch(() => undefined))?.threads;
	if (!threads || before !== requests || !same(ref, comments.ref)) return;
	if (!comments.data) comments.error = '';
	take(threads);
}

/** Writes the open composer's text down; `shut`, it closes. An edit nobody typed in is nothing to keep. */
function write(shut = false) {
	const { ref, composer: c } = comments;
	if (ref && c) keep(ref, placeOf(c), c.body === c.was ? undefined : { ...$state.snapshot(c), shut });
}
function list() {
	const open = comments.composer && placeOf(comments.composer);
	comments.unfinished = Object.entries(comments.ref ? typedIn(comments.ref) : {}).flatMap(([place, c]) => (place === OVERALL || place === open ? [] : [c]));
}
/** The open composer against the threads and drafts read last. */
function settle() {
	const { ref, data, composer: c } = comments;
	if (!ref || !data || !c) return;
	// An answer to a thread off the diff is written in their list.
	if (data.threads.some((t) => t.outdated && t.id === c.replyTo)) comments.showOutdated = true;
	// Opened before the threads were here.
	c.headSha ??= data.headSha;
	const next = settled(c, data.drafts);
	if (next === c) return;
	keep(ref, placeOf(c));
	comments.composer = next;
	write();
}
/** The open composer's text, as it is typed. */
export function typeText(body: string) {
	if (comments.composer) comments.composer.body = body;
	write();
}
/** The review's own text for this PR, kept the same way. */
export const overall = () => (comments.ref && typedIn(comments.ref)[OVERALL]?.body) || '';
export const keepOverall = (body: string) => void (comments.ref && keep(comments.ref, OVERALL, { path: '', side: '', line: 0, body }));


/** Whether a line takes a comment: it is in the PR's diff, on its side. */
export function commentable(s: Spot) {
	return !!comments.data?.lines[s.path]?.keys.includes(`${s.side === 'before' ? 'b' : 'a'}${s.line}`);
}

/** The first of the lines it covers. */
const from = (c: Pick<Composer, 'startLine' | 'line'>) => c.startLine || c.line;
/** The lines a comment covers, in words. */
export const linesOf = (c: Pick<Composer, 'startLine' | 'line' | 'side'>) => `${from(c) < c.line ? `lines ${from(c)}–${c.line}` : `line ${c.line}`}${c.side === 'before' ? ' (old)' : ''}`;

/** Whether a comment can cover one line more, `above` or `below`: it is in the diff, on its side, and the diff is still the
 * one the comment was begun on. A reply stays on its thread's line, and a note on a whole file has none. */
export const canWiden = (c: Composer, to: 'above' | 'below') =>
	!comments.sending && !c.replyTo && c.line > 0 && c.headSha === comments.data?.headSha && commentable({ ...c, line: to === 'above' ? from(c) - 1 : c.line + 1 });
export function widen(c: Composer, to: 'above' | 'below') {
	if (!canWiden(c, to)) return;
	c.startLine = from(c) - (to === 'above' ? 1 : 0);
	if (to === 'below') c.line++;
	const more = c.quote !== undefined && lineText(c.path, c.side, to === 'above' ? c.startLine : c.line);
	if (typeof more === 'string') c.quote = to === 'above' ? `${more}\n${c.quote}` : `${c.quote}\n${more}`;
	write();
}

/** What an unfinished text is, in words. */
export const unfinishedOn = (c: Kept) => `${c.draft ? 'Edit' : c.replyTo ? 'Reply' : 'Comment'} on ${c.path.slice(c.path.lastIndexOf('/') + 1)}, ${linesOf(c)}`;
/** The open composer has no place in the diff: its line or its thread is not there any more. */
export function strayed() {
	const { composer: c, data } = comments;
	if (!c || !data || c.draft) return false;
	return c.replyTo ? !data.threads.some((t) => t.id === c.replyTo) : !commentable(c);
}

/** Where a thread is, in words. */
export const threadPlace = (t: ReviewThread) => `${t.path}:${t.line}${t.side === 'before' ? ' (old)' : ''}`;
/** The last lines of code a thread was written on. */
export const threadHunk = (t: ReviewThread) => t.diffHunk.split('\n').filter((l) => !l.startsWith('@@')).slice(-4).join('\n');
/** Who resolved a thread, where; empty while it is open. */
export const threadStatus = (t: ReviewThread) =>
	[t.forgejoResolvedBy && `Resolved in Forgejo by ${t.forgejoResolvedBy}`, t.localResolved && 'Resolved (local)'].filter(Boolean).join(' · ');

/** Threads on the current diff. Outdated ones are listed apart (`outdatedThreads`). */
export const threadsAt = (s: Spot): ReviewThread[] => (comments.data?.threads ?? []).filter((t) => !t.outdated && at(s)(t));
export const outdatedThreads = () => (comments.data?.threads ?? []).filter((t) => t.outdated);
/** Drafts of new comments on a line; replies show under their thread. */
export const draftsAt = (s: Spot): ReviewDraft[] => (comments.data?.drafts ?? []).filter((d) => !d.replyTo && at(s)(d));
export const repliesTo = (id: string) => (comments.data?.drafts ?? []).filter((d) => d.replyTo === id);

/** The review puts this draft in its text and not under its line: it was written on an earlier commit, or its line isn't in
 * the diff. A local review sends none. */
export const intoText = (d: ReviewDraft) => !!comments.data && !isLocal() && (d.headSha !== comments.data.headSha || !commentable(d));
/** Drafts with no line in the diff to sit under. */
export const strayDrafts = () => (comments.data?.drafts ?? []).filter((d) => !d.replyTo && !commentable(d));

/** A local review's drafts are kept (G14b) until one is posted to the inbox (`postToInbox`). A Local PR (a local ref with a number) sends them, as a PR. */
export const isLocal = () => !!comments.ref?.local && !comments.ref.index;
/** What the page shows, in words. */
export const noun = () => (isLocal() ? 'review' : 'pull request');

/** The lines the comments on several lines cover, an AI finding's and the open composer's too, as `a4 a5 b7`: tinted in the diff. */
export function rangesIn(path: string): string {
	const keys: string[] = [];
	const c = comments.composer;
	for (const d of [...(comments.data?.drafts ?? []).filter((d) => d.id !== c?.draft), ...(c ? [c] : [])]) {
		if (d.path !== path || d.replyTo || from(d) >= d.line) continue;
		for (let l = from(d); l <= d.line; l++) keys.push(`${d.side === 'before' ? 'b' : 'a'}${l}`);
	}
	return keys.filter((k, i) => keys.indexOf(k) === i).join(' ');
}

/** The lines of a file with something under them, as `after:12 before:3`: the slices re-render when it changes. `composer`:
 * it opens under its line, as on the desktop. */
export function spotsIn(path: string, composer: boolean): string {
	const spots: string[] = [];
	const add = (s: Spot) => s.path === path && spots.push(`${s.side}:${s.line}`);
	for (const t of comments.data?.threads ?? []) if (!t.outdated) add(t);
	for (const d of comments.data?.drafts ?? []) if (!d.replyTo) add(d);
	if (comments.posted) add(comments.posted);
	if (composer && comments.composer && !comments.composer.replyTo && !comments.composer.draft) add(comments.composer);
	return spots
		.filter((s, i) => spots.indexOf(s) === i)
		.sort()
		.join(' ');
}

/** Opens a composer, with the text left there before, if any. The one that was open closes. */
export function open(c: Composer) {
	write(true);
	const kept = comments.ref && typedIn(comments.ref)[placeOf(c)];
	comments.composer = kept ?? { ...c, begun: c.line, was: c.draft && c.body, headSha: c.headSha ?? comments.data?.headSha };
	comments.error = '';
	settle();
	write();
	list();
}
/** Opens a comment not sent yet. */
export const edit = (d: ReviewDraft) =>
	open({ path: d.path, side: d.side, line: d.line, startLine: d.startLine, headSha: d.headSha, replyTo: d.replyTo || undefined, draft: d.id, body: d.body });
/** Closes the composer. Its text is kept: only `discard` drops it. */
export function close() {
	write(true);
	comments.composer = undefined;
	list();
}
export const discard = () => done(comments.ref, comments.composer);
/** A text was added, sent or discarded. By then another composer, or another PR, may be open. */
function done(ref: PrRef | undefined, c: Composer | undefined) {
	if (!ref || !c) return;
	keep(ref, placeOf(c));
	if (same(ref, comments.ref) && comments.composer && placeOf(comments.composer) === placeOf(c)) comments.composer = undefined;
	list();
}

/** The commit a comment's lines are of: the one it was begun on. A reply is on its thread, wherever that is now. */
const headOf = (c: Composer) => (!c.replyTo && c.headSha) || (comments.data?.headSha ?? '');

/** Keeps the composer's text as a draft (new, or the draft it edits). */
export async function saveDraft(c: Composer) {
	const at = comments.ref;
	const r = await send((ref) =>
		pr.saveDraft({
			pr: ref,
			draft: { id: c.draft ?? '', path: c.path, side: c.side, line: c.line, startLine: c.startLine ?? 0, body: c.body, replyTo: c.replyTo ?? '', headSha: headOf(c) }
		})
	);
	if (r) done(at, c);
}

export const deleteDraft = (id: string) => run((ref) => pr.deleteDraft({ pr: ref, id }));

/** Posts a local review's draft to the inbox, for the session working in its folder. The draft is gone after it. */
export async function postToInbox({ id, path, side, line }: ReviewDraft) {
	const at = comments.ref;
	const r = await run((ref) => pr.postDraftToInbox({ pr: ref, id }));
	if (r && same(at, comments.ref)) comments.posted = { path, side, line, threadId: r.threadId, sessionId: r.sessionId };
	return !!r;
}

export async function postNow(c: Composer) {
	const at = comments.ref;
	const r = await send((ref) =>
		pr.postComment({ pr: ref, path: c.path, side: c.side, line: c.line, startLine: c.startLine ?? 0, body: c.body, replyTo: c.replyTo ?? '', headSha: headOf(c) })
	);
	if (r) done(at, c);
}

export async function submitReview(event: string, body: string) {
	const at = comments.ref;
	const r = await send((ref) => pr.submitReview({ pr: ref, event, body, headSha: comments.data?.headSha ?? '' }));
	if (r && at) keep(at, OVERALL);
	return r;
}

export const setResolved = (threadId: string, resolved: boolean) => run((ref) => pr.setThreadResolved({ pr: ref, threadId, resolved }));

// What an issue's history says, in words and in groups. Sums over what Anvil sent: no call here.
import type { IconName, Tone } from '@anvil/design-system';
import type { GetIssueResponse, IssueEvent } from '../../client/anvil/v1/issue_pb.ts';

/** An event's snapshot: an object, a plain value (a type), or null. */
const value = (json: string): unknown => JSON.parse(json || 'null');
/** The point of contact's decision on an automated ticket, as its `triage` event names it. */
const TRIAGED: Record<string, string> = {
	block: 'blocked it: the queue holds until main is green',
	defer: 'deferred it: the queue runs past its red commit',
	fix: 'asked you to groom it'
};
/** How the reader groomed it, as its `ready` event names it. */
const GROOMED_BY: Record<string, string> = { created: 'created it', approved: 'approved its proposal', lane_priority: 'set its lane and priority' };
const fields = (json: string) => (value(json) ?? {}) as Record<string, unknown>;
/** A snapshot's field as text: strings and numbers only. */
const text = (v: unknown) => (typeof v === 'string' || typeof v === 'number' ? String(v) : '');
const words = (v: unknown) => text(v).replaceAll('_', ' ');
const who = (e: IssueEvent) => (e.actor === 'reader' ? 'You' : e.actor === 'session' ? `Session ${e.actorRef.slice(0, 8)}` : e.actorRef);

export type Entry =
	| { kind: 'proposal'; at: number; n: number; html: string; markdown: string; decision: string; feedback: string; by: string }
	| { kind: 'conversation'; at: number; html: string; markdown: string }
	| { kind: 'event'; at: number; by: string; action: string; text: string; body: string; html: string };

/** One event in words: what changed, and the text it carries (a comment, a reason, evidence). */
function describe(e: IssueEvent): { text: string; body: string } {
	const [from, to] = [fields(e.fromJson), fields(e.toJson)];
	switch (e.action) {
		case 'state': {
			const ev = to.evidence as { kind?: string; text?: string } | undefined;
			const why = ev ? `Evidence (${ev.kind}): ${ev.text}` : to.reason ? `Reason: ${text(to.reason)}` : '';
			return { text: `${words(from.state)} → ${words(to.state)}${to.goal ? ', with its goal' : ''}`, body: why };
		}
		case 'comment':
			return { text: 'commented', body: text(to.body) };
		case 'ready': {
			// `{ready, how}` since grooming was recorded; a plain true/false before.
			const on = value(e.toJson) === true || to.ready === true;
			const how = GROOMED_BY[text(to.how)];
			return { text: on ? `marked it ready for work${how ? `: ${how}` : ''}` : 'marked it not ready', body: '' };
		}
		case 'triage':
			return { text: TRIAGED[text(to.decision)] ?? `decided it: ${text(to.decision)}`, body: '' };
		case 'type':
			return { text: `type ${words(value(e.fromJson))} → ${words(value(e.toJson))}`, body: '' };
		case 'edited': {
			const wording = (v: Record<string, unknown>) => ['title', 'body'].filter((k) => k in v).map((k) => text(v[k]) || '(empty)').join('\n\n');
			return { text: `changed the ${['title', 'body'].filter((k) => k in to).join(' and ').replace('body', 'text')}`, body: `Was:\n${wording(from)}\n\nNow:\n${wording(to)}` };
		}
		case 'saved':
			return { text: 'saved it: open', body: '' };
		case 'filed':
			if (to.itsaplan) return { text: `${to.from ? 'took it from' : 'filed it on'} itsaplan: ${text(to.itsaplan)}`, body: '' };
			return { text: 'filed it on Forgejo', body: text(to.url) };
		case 'itsaplan':
			return { text: `on itsaplan: ${text(to.made)}`, body: '' };
		case 'lane':
			return { text: `lane ${text(from.lane) || 'none'}, priority ${text(from.priority) || 'none'} → lane ${text(to.lane) || 'none'}, priority ${text(to.priority) || 'none'}`, body: '' };
		case 'milestone':
			return { text: `milestone ${text(from.milestone) || 'none'} → ${text(to.milestone) || 'none'}`, body: '' };
		case 'conversation':
			return { text: 'read the conversation again', body: '' };
		case 'archived':
			return { text: 'archived it', body: text(to.why) };
		case 'unarchived':
			return { text: 'unarchived it', body: '' };
		case 'created':
			return { text: `recorded it: ${words(to.type)}, open`, body: text(to.replaces) ? `Was: ${text(to.replaces)}` : '' };
		case 'unqueued':
			return { text: 'unqueued', body: to.reason ? `Reason: ${text(to.reason)}` : '' };
		case 'merge_mark':
			return { text: to.readerMerges === true ? 'will merge its PR' : 'left its merge to the point of contact', body: '' };
		case 'cause': {
			// A Local PR's url is `local:<folder>#<number>`, a forge's ends in `/pulls/<number>`.
			const named = text(to.text);
			if (to.kind === 'pr') return { text: `named its cause: PR #${/\d+$/.exec(named)?.[0] ?? '?'}`, body: named };
			if (to.kind === 'commit') return { text: `named its cause: commit ${named.slice(0, 10)}`, body: '' };
			return { text: 'named its cause: no merged change', body: `Reason: ${named}` };
		}
		case 'linked':
			return { text: `linked PR #${text(to.pr)}`, body: text(to.url) };
		default:
			return { text: e.action, body: '' };
	}
}

/** The issue's one timeline, oldest first: proposals with their decisions, the conversation, changes and comments. */
export function timelineOf(got: GetIssueResponse): Entry[] {
	// A proposal and its decision are one entry, by whoever proposed it.
	const proposedBy = new Map(got.events.filter((e) => e.action === 'proposed').map((e) => [Number(fields(e.toJson).proposal), who(e)]));
	const out: Entry[] = got.stages
		.filter((s) => s.stage === 'proposal')
		.map((s) => {
			const j = fields(s.json);
			return {
				kind: 'proposal',
				at: Number(s.createdMs),
				n: s.n,
				html: s.html,
				markdown: s.markdown,
				decision: words(j.decision ?? 'not decided'),
				feedback: text(j.feedback),
				by: proposedBy.get(s.n) ?? ''
			};
		});
	const talk = got.stages.find((s) => s.stage === 'interview');
	if (talk) out.push({ kind: 'conversation', at: Number(talk.createdMs), html: talk.html, markdown: talk.markdown });
	for (const e of got.events) {
		if (e.action === 'proposed' || e.action === 'decided') continue;
		out.push({ kind: 'event', at: Number(e.atMs), by: who(e), action: e.action, html: e.bodyHtml, ...describe(e) });
	}
	return out.sort((a, b) => a.at - b.at);
}

export const isComment = (e: Entry) => e.kind === 'event' && e.text === 'commented';

export const STATE_WORDS: Record<string, string> = { open: 'Open', in_progress: 'In progress', closed: 'Closed', parked: 'Parked' };
export const STATE_TONES: Record<string, Tone> = { open: 'muted', in_progress: 'warn', closed: 'open', parked: 'draft' };
export const ICONS: Record<string, IconName> = {
	state: 'target',
	ready: 'check',
	type: 'edit',
	edited: 'edit',
	saved: 'plus',
	created: 'plus',
	filed: 'external',
	itsaplan: 'external',
	lane: 'folder',
	milestone: 'folder',
	conversation: 'chat',
	archived: 'archive',
	unarchived: 'refresh',
	linked: 'branch',
	cause: 'search',
	queued: 'play',
	merge_mark: 'play'
};

export type Group = { key: string; state: string; from: number; to: number; entries: Entry[] };
/** The entries in the order asked for: all together, or each under the stretch of a state it happened in. */
export function groupsOf(entries: Entry[], stretches: { state: string; startedMs: bigint; endedMs: bigint }[], byState: boolean, newest: boolean): Group[] {
	const order = <T>(xs: T[]) => (newest ? [...xs].reverse() : xs);
	if (!byState || !stretches.length) return [{ key: 'all', state: '', from: 0, to: 0, entries: order(entries) }];
	const out: Group[] = stretches.map((st, k) => ({ key: String(k), state: st.state, from: Number(st.startedMs), to: Number(st.endedMs), entries: [] }));
	// One before the first stretch (its proposal) goes under the first.
	for (const e of entries) out[Math.max(0, out.findLastIndex((g) => g.from <= e.at))].entries.push(e);
	return order(out.filter((g) => g.entries.length).map((g) => ({ ...g, entries: order(g.entries) })));
}

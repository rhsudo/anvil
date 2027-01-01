// The Inbox's behaviour, written once for both layouts (Desktop.svelte, Phone.svelte): what the lists show, what is open,
// the @ list, the picks and every call to the server. What the reader does in steps is the machine's (machine.ts); the
// live lists are the server's (../inbox.svelte.ts).
import { onDestroy, onMount, untrack } from 'svelte';
import { createActor, waitFor } from 'xstate';
import { goto } from '$app/navigation';
import { resolve } from '$app/paths';
import { page } from '$app/state';
import { goal, inbox, issue, local } from '#lib/api.ts';
import { inboxList } from '#lib/inbox.svelte.ts';
import { proposals } from '#lib/issues.svelte.ts';
import { mentionAt, mentionCandidates, namesOne, reachable, stillShut, tagLabel } from '#lib/mentions.ts';
import { assistant, mode, pairAvailable } from '#lib/mode.svelte.ts';
import { shown } from '#lib/shown.svelte.ts';
import { keepTyped, takeTyped } from '#lib/signIn.ts';
import { folderName, kindLabel, sessionName, sessions } from '#lib/terminals.svelte.ts';
import type { InboxMessage, InboxQuestion, InboxThread } from '../../client/anvil/v1/inbox_pb.ts';
import type { Proposal } from '../../client/anvil/v1/issue_pb.ts';
import type { TerminalSession } from '../../client/anvil/v1/terminal_pb.ts';
import { draftOf, errorOf, inboxMachine, openOf, type Draft } from './machine.ts';

/** One line of the list: something that waits for the reader, or a thread. */
export interface InboxRow {
	kind: 'proposal' | 'step' | 'ci' | 'thread';
	id: string;
	/** The Inbox's query that opens it. */
	query: string;
	current: boolean;
	title: string;
	sub: string;
	at?: string;
	dot?: 'warning' | 'danger';
}

const PROPOSAL: Record<string, string> = { issue: 'Issue', interview: 'Interview', facts: 'Facts', plan: 'Plan', draft: 'Plan', verify: 'Verify correction' };
const MARK: Record<string, string> = { touched: 'touched by the change', flake: 'known flake' };

/** A failure's mark, in words. */
export const markOf = (mark: string) => MARK[mark] ?? mark;
export const author = (m: InboxMessage) => (m.author === 'reader' ? 'You' : m.sender || m.authorName);

const stepKey = (s: { goalId: string; stepId: string }) => `${s.goalId} ${s.stepId}`;
const sessionOf = (id: string) => sessions.list.find((s) => s.id === id);
const pickKey = (m: InboxMessage, q: InboxQuestion) => `${m.id}/${q.id}`;

/** The Inbox of one page: create it as the page starts. It outlives a change of layout, with what was typed. */
export class Inbox {
	#actor = createActor(inboxMachine, { input: { drafts: takeTyped<Record<string, Draft>>('inbox') } });
	#at = $state.raw(this.#actor.getSnapshot());
	readonly #draft = $derived(draftOf(this.#at.context));
	readonly #open = $derived({ kind: this.#at.value.open, id: this.#at.context.id });
	readonly kind = $derived(this.#open.kind);
	readonly busy = $derived(this.#at.matches({ call: 'calling' }));
	readonly error = $derived(errorOf(this.#at));

	repoFilter = $state('');
	/** The Closed filter: closed threads instead of open ones. */
	showClosed = $state(false);
	/** The added repositories, for a new thread and the filter. */
	added = $state<{ path: string; name: string }[]>([]);
	#rerun = $state({ id: '', how: '' });
	/** How the open red CI card's rerun went. */
	readonly rerunHow = $derived(this.kind === 'ci' && this.#rerun.id === this.#open.id ? this.#rerun.how : '');
	/** The ages move on while the page stays open. */
	now = $state(Date.now());
	/** What scrolls the open thread. */
	pane = $state<HTMLElement>();
	/** The Anvil key of each named goal's issue. */
	goalKeys = $state<Record<string, string>>({});
	/** The reader's picks per message and question. */
	#picks = $state<Record<string, string[]>>({});
	/** The @ a pick or Escape closed (`stillShut`). */
	#shut = $state<{ at: number; query: string } | null>(null);
	#picked = $state(0);

	// Quiet mode hides the agents' proposals and a goal's manual steps (kept, and back in Assistant mode); red CI stays.
	readonly #steps = $derived(assistant() ? inboxList.steps : []);
	readonly #asked = $derived(
		(assistant() ? proposals.list : []).flatMap((p) => {
			const s = sessionOf(p.sessionId);
			return s ? [{ p, s }] : [];
		})
	);

	readonly thread = $derived(this.kind === 'thread' ? inboxList.threads.find((t) => t.id === this.#open.id) : undefined);
	readonly step = $derived(this.kind === 'step' ? this.#steps.find((s) => stepKey(s) === this.#open.id) : undefined);
	readonly stepSession = $derived(this.step ? sessionOf(this.step.sessionId) : undefined);
	readonly ci = $derived(this.kind === 'ci' ? inboxList.ci.find((c) => c.id === this.#open.id) : undefined);
	readonly proposal = $derived(this.kind === 'proposal' ? this.#asked.find((a) => a.p.sessionId === this.#open.id) : undefined);
	/** The proposing session, there also once the proposal is decided. */
	readonly proposalSession = $derived(this.kind === 'proposal' ? sessionOf(this.#open.id) : undefined);
	readonly proposalName = $derived(this.proposal ? this.#proposalName(this.proposal) : undefined);

	/** Why what is open doesn't wait for the reader: a link, a notification's too, may be older than its answer. Empty while
	 * it does. */
	readonly settled = $derived.by(() => {
		const { kind, thread } = this;
		if (kind === 'nothing' || kind === 'new') return '';
		if (!sessions.loaded || !mode.known) return 'Loading…';
		const hidden = `${pairAvailable() ? 'Pair' : 'Quiet'} mode hides it, and it still waits for you: Assistant mode shows it.`;
		switch (kind) {
			case 'proposal':
				if (this.proposal) return '';
				return !assistant() && proposals.list.some((p) => p.sessionId === this.#open.id) ? hidden : 'Decided: that proposal no longer waits for you.';
			case 'step':
				if (this.step) return '';
				return !assistant() && inboxList.steps.some((s) => stepKey(s) === this.#open.id) ? hidden : 'Ticked: that step no longer waits for you.';
			case 'ci':
				return this.ci ? '' : 'CI is green there again: nothing waits for you.';
			case 'thread':
				if (!thread) return 'That thread is no longer here.';
				if (thread.waiting) return '';
				if (thread.closed) return 'Closed: nothing in this thread waits for you.';
				// One the reader started, and no one has answered, never waited.
				return thread.messages.some((m) => m.author !== 'reader') ? 'Answered: nothing in this thread waits for you.' : '';
		}
	});

	readonly repos = $derived(
		[...this.added.map((r) => r.path), ...inboxList.threads.map((t) => t.repo), ...this.#asked.map((a) => a.s.repo), ...this.#steps.map((s) => s.repo), ...inboxList.ci.map((c) => c.repo)]
			.filter((path, at, all) => path && all.indexOf(path) === at)
			.sort((a, b) => folderName(a).localeCompare(folderName(b)))
	);
	readonly repoOptions = $derived([{ value: '', label: 'All repositories' }, ...this.repos.map((r) => ({ value: r, label: folderName(r) }))]);
	readonly newRepoOptions = $derived([{ value: '', label: 'Repository…', disabled: true }, ...this.added.map((r) => ({ value: r.path, label: r.name }))]);

	/** What waits for the reader outside the threads. */
	readonly waiting = $derived<InboxRow[]>([
		...this.#asked
			.filter((a) => this.#inRepo(a.s.repo))
			.map((a) => this.#row('proposal', a.p.sessionId, { title: this.#proposalName(a), sub: `${folderName(a.s.repo)} · ${sessionName(a.s)}`, dot: 'warning' })),
		...this.#steps
			.filter((s) => this.#inRepo(s.repo))
			.map((s) => this.#row('step', stepKey(s), { title: `Check step ${s.stepId}: ${s.text}`, sub: `${folderName(s.repo)} · group ${s.groupN} of ${s.goalTitle}`, at: s.at, dot: 'warning' })),
		...inboxList.ci
			.filter((c) => this.#inRepo(c.repo))
			.map((c) => this.#row('ci', c.id, { title: `CI red on ${c.target}: ${c.failures.length} ${c.failures.length === 1 ? 'failure' : 'failures'}`, sub: `${folderName(c.repo)} · ${c.sha.slice(0, 10)}`, at: c.at, dot: 'danger' }))
	]);
	readonly threads = $derived<InboxRow[]>(
		inboxList.threads
			.filter((t) => this.#inRepo(t.repo) && t.closed === this.showClosed)
			.map((t) => {
				const last = t.messages.at(-1);
				const words = last ? `${author(last)}: ${last.body.replace(/[*_`#>]+/g, '').replace(/\s+/g, ' ')}` : '';
				return this.#row('thread', t.id, { title: t.subject, sub: `${folderName(t.repo)} · ${words}`, at: last?.at, dot: t.waiting ? 'warning' : undefined });
			})
	);

	/** The sessions a tag reaches, each with its name on a chip. */
	readonly #reachable = $derived(sessions.list.filter(reachable));
	readonly taggable = $derived(
		this.#reachable.map((s) => {
			const name = sessionName(s);
			/** Every reply here reaches it, tagged or not (the server's rule). */
			const always = !!this.thread?.hears.includes(s.id);
			const twin = this.#reachable.some((o) => o.id !== s.id && sessionName(o) === name);
			return { id: s.id, name, label: tagLabel(name, kindLabel(s.kind), twin), full: `${name}${twin ? ` · ${kindLabel(s.kind)}` : ''}`, on: always || this.#draft.tags.includes(s.id), always, title: always ? `${name} gets every reply here` : name };
		})
	);
	/** The reply would reach no session: none is tagged, by its chip or its name typed, and the thread has none of its own. */
	readonly unheard = $derived(!!this.thread && sessions.loaded && !this.taggable.some((s) => s.on) && !namesOne(this.body, this.taggable.map((s) => s.name)));

	// The @ list: typing @ offers the repository's running repository and goal sessions; a pick tags it.
	readonly #typing = $derived(mentionAt(this.body));
	readonly choices = $derived(
		this.#typing && !stillShut(this.#typing, this.#shut)
			? mentionCandidates(sessions.list, this.kind === 'new' ? this.newRepo : (this.thread?.repo ?? ''), this.#typing.query, sessionName).map((s) => ({ id: s.id, name: sessionName(s) }))
			: []
	);
	/** The pick, within the list: it can shrink under it (another repository chosen, a session ended). */
	readonly active = $derived(Math.min(this.#picked, this.choices.length - 1));

	constructor() {
		this.#actor.subscribe((at) => (this.#at = at));
		this.#actor.start();
		keepTyped('inbox', () => this.#at.context.drafts);
		onDestroy(() => this.#actor.stop());

		$effect.pre(() => {
			const open = openOf(page.url.searchParams);
			untrack(() => {
				if (open.kind === this.#open.kind && open.id === this.#open.id) return;
				this.#actor.send({ type: 'OPEN', open });
			});
		});

		onMount(() => {
			void local.getLocal({}).then(
				(r) => (this.added = r.repos.map((x) => ({ path: x.path, name: x.name }))),
				() => {}
			);
			const tick = setInterval(() => (this.now = Date.now()), 15_000);
			return () => clearInterval(tick);
		});

		// What is open goes when the reader leaves its list: another repository picked, or Closed toggled away from it. The
		// first run is the page's arrival: a link may open a closed thread, or one of another repository.
		let arrived = false;
		$effect(() => {
			void [this.repoFilter, this.showClosed];
			untrack(() => {
				if (!arrived) {
					arrived = true;
					return;
				}
				const repo = this.thread?.repo ?? this.step?.repo ?? this.ci?.repo ?? this.proposal?.s.repo;
				if ((repo !== undefined && !this.#inRepo(repo)) || (this.thread && this.thread.closed !== this.showClosed)) void goto(resolve('/inbox'));
			});
		});

		// The goals' keys are read once per goal (a key, once set, never changes); a goal tried once is never read again,
		// found or not. Not reactive on purpose: adding to it must not run the effect again.
		// eslint-disable-next-line svelte/prefer-svelte-reactivity
		const tried = new Set<string>();
		$effect(() => {
			const named = [...(this.thread?.messages.map((m) => m.goalId) ?? []), this.step?.goalId ?? ''];
			const fresh = named.filter((id) => id && !tried.has(id));
			if (!fresh.length) return;
			fresh.forEach((id) => tried.add(id));
			Promise.all([goal.listGoals({}), issue.listIssues({})])
				.then(([gs, is]) => {
					const keyOf = Object.fromEntries(is.issues.map((i) => [i.id, i.key]));
					for (const g of gs.goals) if (keyOf[g.issueId]) this.goalKeys[g.id] = keyOf[g.issueId];
				})
				.catch(() => {});
		});

		$effect(() => {
			void this.#typing?.query;
			this.#picked = 0;
		});

		// A thread opens at its newest message, in another layout too; a new one keeps the view at the bottom when the
		// reader was there.
		let seen: { id: string; count: number; el?: HTMLElement } = { id: '', count: 0 };
		$effect(() => {
			const id = this.thread?.id ?? '';
			const count = this.thread?.messages.length ?? 0;
			const el = this.pane;
			untrack(() => {
				if (!el || !id) return;
				const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
				const jump = id !== seen.id || el !== seen.el || (count > seen.count && atBottom);
				seen = { id, count, el };
				if (jump) requestAnimationFrame(() => el.scrollTo({ top: el.scrollHeight }));
			});
		});
	}

	/** A row's repository is the filter's, or a folder inside it (a session started in a subfolder). */
	#inRepo(path: string) {
		return !this.repoFilter || path === this.repoFilter || path.startsWith(`${this.repoFilter}/`);
	}
	#proposalName({ p, s }: { p: Proposal; s: TerminalSession }) {
		return `${PROPOSAL[p.kind] ?? 'Proposal'}: ${p.title || sessionName(s)}`;
	}
	#row(kind: InboxRow['kind'], id: string, row: Pick<InboxRow, 'title' | 'sub' | 'at' | 'dot'>): InboxRow {
		return { kind, id, query: `${kind}=${encodeURIComponent(id)}`, current: kind === this.#open.kind && id === this.#open.id, ...row };
	}

	#write = (draft: Partial<Draft>) => this.#actor.send({ type: 'WRITE', draft });
	get body() {
		return this.#draft.body;
	}
	set body(body) {
		this.#write({ body });
	}
	get subject() {
		return this.#draft.subject;
	}
	set subject(subject) {
		this.#write({ subject });
	}
	get newRepo() {
		return this.#draft.repo;
	}
	set newRepo(repo) {
		this.#write({ repo });
	}
	/** What the reader checked, for a step. */
	get note() {
		return this.#draft.note;
	}
	set note(note) {
		this.#write({ note });
	}

	toggleTag(id: string) {
		if (this.thread?.hears.includes(id)) return;
		const tags = this.#draft.tags;
		this.#write({ tags: tags.includes(id) ? tags.filter((t) => t !== id) : [...tags, id] });
	}

	pickMention({ id, name }: { id: string; name: string }) {
		const typing = this.#typing;
		if (!typing) return;
		const tags = this.#draft.tags;
		this.#write({ body: `${this.body.slice(0, typing.at)}@${name} `, tags: tags.includes(id) ? tags : [...tags, id] });
		this.#shut = { at: typing.at, query: `${name} ` };
	}

	/** A key in the message box: true when the open @ list took it. */
	mentionKey = (e: KeyboardEvent) => {
		const n = this.choices.length;
		if (!n || !this.#typing) return false;
		if (e.key === 'ArrowDown') this.#picked = (this.active + 1) % n;
		else if (e.key === 'ArrowUp') this.#picked = (this.active - 1 + n) % n;
		else if (e.key === 'Enter' || e.key === 'Tab') this.pickMention(this.choices[this.active]);
		else if (e.key === 'Escape') this.#shut = this.#typing;
		else return false;
		return true;
	};

	/** Ends when the call has, and the lists show it (`shows`). */
	#call = async (call: () => Promise<unknown>, { then, shows }: { then?: Partial<Draft>; shows?: () => boolean } = {}) => {
		const shownCall = async () => {
			await call();
			if (shows) await shown(shows);
		};
		this.#actor.send({ type: 'CALL', call: shownCall, then });
		// The page can be left meanwhile, which stops the machine.
		await waitFor(this.#actor, (s) => !s.matches({ call: 'calling' })).catch(() => {});
	};
	#threadOf = (id: string) => inboxList.threads.find((t) => t.id === id);
	/** A message as the list has it now. */
	#now = (id: string) => inboxList.threads.flatMap((t) => t.messages).find((m) => m.id === id);

	send = async () => {
		const { thread } = this;
		if (!thread) return;
		const { body, tags } = this.#draft;
		const had = thread.messages.length;
		await this.#call(() => inbox.sendMessage({ threadId: thread.id, body, tags }), { then: { body: '', tags: [] }, shows: () => this.#threadOf(thread.id)?.messages.length !== had });
	};

	start = () => {
		const { repo, subject, body, tags } = this.#draft;
		return this.#call(
			async () => {
				const { threadId } = await inbox.startThread({ repo, subject, body, tags });
				await shown(() => !!this.#threadOf(threadId));
				if (this.kind === 'new') void goto(resolve(`/inbox?thread=${encodeURIComponent(threadId)}`));
			},
			{ then: { body: '', subject: '', tags: [] } }
		);
	};

	/** Whether the reader picked `option`, or answered with it. */
	chose(m: InboxMessage, q: InboxQuestion, option: string) {
		return (q.answer.length ? q.answer : (this.#picks[pickKey(m, q)] ?? [])).includes(option);
	}

	pick(m: InboxMessage, q: InboxQuestion, option: string) {
		const k = pickKey(m, q);
		const now = this.#picks[k] ?? [];
		this.#picks[k] = q.multiple ? (now.includes(option) ? now.filter((o) => o !== option) : [...now, option]) : [option];
	}

	/** Sends the picks of `questions`: a message's, or some of them. */
	answer(m: InboxMessage, questions = m.questions) {
		const answers = questions.filter((q) => !q.answer.length && this.#picks[pickKey(m, q)]?.length).map((q) => ({ questionId: q.id, optionIds: this.#picks[pickKey(m, q)] }));
		return this.#call(() => inbox.answerQuestions({ messageId: m.id, answers }), {
			shows: () => answers.every((a) => this.#now(m.id)?.questions.find((q) => q.id === a.questionId)?.answer.length !== 0)
		});
	}

	release(m: InboxMessage) {
		return this.#call(() => inbox.releaseMessage({ messageId: m.id }), { shows: () => !this.#now(m.id)?.held });
	}

	close({ id }: InboxThread) {
		return this.#call(async () => {
			await inbox.closeThread({ threadId: id });
			await shown(() => this.#threadOf(id)?.closed !== false);
			// A closed thread leaves the open list, and the screen with it.
			if (!this.showClosed && this.thread?.id === id) void goto(resolve('/inbox'));
		});
	}

	tick({ goalId, stepId }: { goalId: string; stepId: string }) {
		const reason = this.note.trim();
		return this.#call(() => goal.tickStep({ goalId, stepId, reason }), { then: { note: '' }, shows: () => !inboxList.steps.some((s) => s.goalId === goalId && s.stepId === stepId) });
	}

	rerun({ id }: { id: string }) {
		return this.#call(async () => (this.#rerun = { id, how: (await inbox.rerunCi({ id })).how }));
	}
}

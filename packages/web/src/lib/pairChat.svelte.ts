// A repository's Pair conversation as its page shows it, on a computer (PairPane) and on a phone (PhonePair): the chat pi
// runs, its model, and the reader's questions, Stop and Clear.
import { untrack } from 'svelte';
import { PairRole, PairTurnState } from '../client/anvil/v1/pair_pb.ts';
import { ai, loadAi } from './ai.svelte.ts';
import { pair } from './api.ts';
import { pairAvailable } from './mode.svelte.ts';
import { askPair, clearPair, followPair, openPairChat, pairFor, readPair, settlePair, stopPair } from './pairState.svelte.ts';

/** One repository's Pair: create it as its component starts, one per repository (`{#key}`), so a late answer can't reach another's. */
export class PairChat {
	/** The model the next answer runs: OpenPair's answer, then the reader's pick. */
	model = $state('');
	/** The chat as last opened; a new key remounts the conversation (a model change or Clear reopens pi). */
	opened = $state<{ chatId: string; key: number }>();
	/** pi is writing a reply in the chat. */
	#chatRunning = $state(false);
	#opens = 0;
	/** Ends as the page goes. */
	#gone = new AbortController();
	#following?: AbortController;
	readonly state = $derived.by(() => pairFor(this.repo));
	readonly busy = $derived(this.#chatRunning || this.state.running || this.state.asking);
	readonly #answer = $derived(this.state.turns.findLast((t) => t.role === PairRole.PAIR));
	/** The last answer, once written: its sources, or that it has none. */
	readonly done = $derived(this.#answer?.state === PairTurnState.DONE ? this.#answer : undefined);
	readonly models = $derived.by(() => {
		const listed = ai.models.map((m) => ({ value: m.id, label: m.id }));
		return this.model && !listed.some((m) => m.value === this.model) ? [{ value: this.model, label: this.model }, ...listed] : listed;
	});
	readonly errors = $derived([this.state.actionError, this.state.streamError, this.state.error].filter(Boolean));

	constructor(readonly repo: string) {
		$effect(() => {
			if (!pairAvailable() || !this.repo) return;
			const gone = (this.#gone = new AbortController());
			untrack(this.start);
			return () => gone.abort();
		});
	}

	start = () => {
		const { repo } = this;
		this.opened = undefined;
		this.model = '';
		this.#chatRunning = false;
		void loadAi();
		void readPair(repo, pair);
		// Refused only while an answer runs on settings the chat no longer has: open once it ends.
		void this.open('').then(async () => {
			if (this.opened) return;
			await settlePair(repo, pair);
			await this.open('');
		});
	};

	open = async (pick: string) => {
		const key = ++this.#opens;
		const r = await openPairChat(this.repo, pick, pair);
		// Asked again meanwhile: that answer counts.
		if (!r || key !== this.#opens) return;
		this.model = r.model;
		this.opened = { chatId: r.chatId, key };
	};

	clear = async () => {
		if (!(await clearPair(this.repo, pair))) return;
		await readPair(this.repo, pair);
		await this.open(this.model);
	};

	/** False: it wasn't sent, and `errors` says why. */
	ask = async (text: string) => {
		await askPair(this.repo, text, [], pair, this.model);
		if (this.state.actionError) return false;
		void this.#follow();
		// Until pi starts, or the answer ended before it did (a refusal to start).
		await settlePair(this.repo, pair, (running) => !running || this.#chatRunning);
		return true;
	};

	stop = async () => {
		await stopPair(this.repo, pair);
		await settlePair(this.repo, pair);
	};

	/** pi started or ended a reply, also one found running as the page opens. */
	onrunning = (running: boolean) => {
		this.#chatRunning = running;
		if (running) void this.#follow();
	};

	/** Reads Pair's turns until its answer ends, and its sources with it. */
	#follow = async () => {
		const gone = this.#gone;
		if (this.#following === gone) return;
		this.#following = gone;
		await followPair(this.repo, pair, gone.signal);
		if (this.#following === gone) this.#following = undefined;
	};
}

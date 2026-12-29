// New issue's behaviour, written once for its layouts (Desktop.svelte, Phone.svelte): you choose its type and write the
// problem, then start Claude Code or pi on it. A bug or work is drafted from your words, asking only what they leave
// open; an idea is an interview. The agent works in its terminal, using Anvil's own CLI directory with the new-issue
// skill and Anvil's MCP tools, and proposes the issue for your decision. Or Save as written keeps your own words as the
// issue, with no session.
import { ConnectError } from '@connectrpc/connect';
import { onMount } from 'svelte';
import { goto } from '$app/navigation';
import { resolve } from '$app/paths';
import { page } from '$app/state';
import { loadAi, piModels } from '#lib/ai.svelte.ts';
import { issue, local, terminal } from '#lib/api.ts';
import { assistant } from '#lib/mode.svelte.ts';
import { phoneWindow } from '#lib/phone.svelte.ts';
import { keepTyped, takeTyped } from '#lib/signIn.ts';
import { showInDock } from '#lib/terminals.svelte.ts';
import { asWritten } from './words.ts';

// A correction comes from its goal's page: it needs the goal it changes.
export const TYPES = [
	{ id: 'bug', label: 'Bug', title: 'Drafted from your words; asks only what they leave open' },
	{ id: 'work', label: 'Work', title: 'Drafted, then a short scope check' },
	{ id: 'idea', label: 'Idea', title: 'An interview, one question at a time' }
];
const PLACEHOLDERS: Record<string, string> = {
	bug: "What's broken: what you did, what happened, what you expected, any evidence.",
	work: 'The change you want, and how to tell it is done.',
	idea: 'The idea, in your words. The agent asks the rest, one question at a time.'
};

interface Typed {
	cwd: string;
	type: string;
	title: string;
	words: string;
	agent: string;
	model: string;
}

/** One New issue form: create it as its component starts. */
export class NewIssue {
	/** The repository's folder. */
	cwd = $state('');
	type = $state('bug');
	words = $state('');
	/** Save as written only: an agent writes its own title. The phone has no field for it. */
	title = $state('');
	/** The agent the phone's one button starts; the desktop has a button for each. */
	agent = $state('claude');
	/** pi's model; empty is its default. */
	model = $state('');
	busy = $state(false);
	error = $state('');
	/** The phone's last start or save, until the next one: it stays on the form and says where the issue is. */
	done = $state<{ session: string } | { issue: string; title: string }>();
	/** The repositories to pick from, on New issue's own page. */
	repos = $state<{ value: string; label: string; disabled?: boolean }[]>([]);
	// Quiet mode: no agent, so Save as written is the way, and nothing names one.
	readonly placeholder = $derived(assistant() ? PLACEHOLDERS[this.type] : PLACEHOLDERS[this.type].replace(/ The agent .*$/, ''));
	readonly ready = $derived(!this.busy && !!this.cwd && !!this.words.trim());
	/** Every agent the phone offers, pi once for each model. */
	readonly agents = $derived([{ value: 'claude', label: 'Claude Code' }, ...piModels(this.model).map((m) => ({ value: `pi ${m.value}`, label: `pi · ${m.value || 'its default model'}` }))]);
	readonly #started: (id: string) => void;

	/** In a repository's own form, `cwd` is given. On New issue's own page it is picked, and what was typed is kept over a sign-in. */
	constructor(cwd = '', started = showInDock) {
		this.cwd = cwd;
		this.#started = started;
		if (cwd) return;
		Object.assign(this, takeTyped<Typed>('new-issue'));
		keepTyped('new-issue', (): Typed => ({ cwd: this.cwd, type: this.type, title: this.title, words: this.words, agent: this.agent, model: this.model }));
		onMount(() => {
			void loadAi();
			void this.#call(async () => {
				const { repos } = await local.getLocal({});
				this.repos = [{ value: '', label: 'Repository…', disabled: true }, ...repos.map((r) => ({ value: r.path, label: r.name }))];
				// The one its link names (Local's), else the only one.
				const asked = page.url.searchParams.get('repo');
				this.cwd ||= (repos.length === 1 ? repos[0] : repos.find((r) => r.path === asked))?.path ?? '';
			});
		});
	}

	/** The phone's pick, an agent and its model in one. */
	get picked() {
		return this.agent === 'pi' ? `pi ${this.model}` : this.agent;
	}
	set picked(value: string) {
		[this.agent, this.model] = value.startsWith('pi ') ? ['pi', value.slice(3)] : [value, this.model];
	}

	start = (kind = this.agent) =>
		this.#call(async () => {
			const { words } = this;
			const r = await terminal.startTerminal({ kind, cwd: this.cwd, prompt: words, purpose: 'issue', issueType: this.type, model: kind === 'pi' ? this.model : '' });
			const session = r.session?.id ?? '';
			this.#sent(words);
			if (this.#stays()) this.done = { session };
			else this.#started(session);
		});

	/** Your own words, saved as they are: no session, no model. */
	save = () =>
		this.#call(async () => {
			const { words } = this;
			const written = this.title.trim() ? { title: this.title, body: words } : asWritten(words);
			const r = await issue.createIssue({ cwd: this.cwd, type: this.type, ...written });
			const id = r.issue?.id ?? '';
			this.#sent(words);
			if (this.#stays()) this.done = { issue: id, title: written.title };
			else await goto(resolve(`/local/issue?id=${encodeURIComponent(id)}`));
		});

	/** The phone's own page says what came of it; everywhere else the reader goes there. */
	#stays = () => this.repos.length > 0 && phoneWindow();

	/** The form is empty for the next one, but for what was typed meanwhile. */
	#sent(words: string) {
		if (this.words !== words) return;
		this.words = '';
		this.title = '';
	}

	async #call(work: () => Promise<void>) {
		this.busy = true;
		this.error = '';
		this.done = undefined;
		try {
			await work();
		} catch (err) {
			this.error = ConnectError.from(err).rawMessage;
		} finally {
			this.busy = false;
		}
	}
}

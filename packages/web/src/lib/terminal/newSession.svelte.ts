// Starting a session, for the console's forms (NewTerminal, TerminalDock) and the phone's New session.
import { piModels } from '../ai.svelte.ts';
import { local, terminal } from '../api.ts';
import { isLive } from '../consoleLayout.ts';
import { assistant } from '../mode.svelte.ts';
import { Starter, type Cli } from '../starter.svelte.ts';
import { dock, sessions } from '../terminals.svelte.ts';
import type { LocalRepo } from '../../client/anvil/v1/local_pb.ts';
import { Calls } from './calls.svelte.ts';

const AGENTS: { kind: Cli; label: string }[] = [
	{ kind: 'claude', label: 'Claude Code' },
	{ kind: 'pi', label: 'pi' }
];
const SHELL = { kind: 'shell', label: 'Shell' };

/** A session in a folder: Claude Code or pi, with a first prompt or a conversation resumed by its id, or a shell. */
export class NewSession extends Calls {
	readonly starter = new Starter(() => this.#cwd());
	#shell = $state(false);
	prompt = $state('');
	resume = $state('');
	/** The reader asked to resume a conversation by its id (Resume by id…). */
	asking = $state(false);
	// Quiet mode offers a shell only; the reader's pick comes back with Assistant mode.
	readonly kinds = $derived(assistant() ? [...AGENTS.map((a) => ({ ...a, label: this.starter.label(a.kind) })), SHELL] : [SHELL]);
	readonly kind = $derived(assistant() && !this.#shell ? this.starter.cli : 'shell');
	/** pi starts a conversation; one reopened by its id is sent no model. */
	readonly picksModel = $derived(this.kind === 'pi' && !this.resume.trim());
	readonly models = $derived(piModels(this.starter.piModel));
	readonly #cwd: () => string;
	readonly #started: (id: string) => void;

	constructor(cwd: () => string, started: (id: string) => void) {
		super();
		this.#cwd = cwd;
		this.#started = started;
	}

	pick = (kind: string) => {
		this.#shell = kind === SHELL.kind;
		if (!this.#shell) this.starter.cli = kind as Cli;
	};

	start = () =>
		this.act(async () => {
			const agent = this.kind !== 'shell';
			const r = await terminal.startTerminal({
				kind: this.kind,
				cwd: this.#cwd(),
				prompt: agent && !this.resume.trim() ? this.prompt : '',
				resume: agent ? this.resume.trim() : '',
				model: agent && !this.resume.trim() ? this.starter.model() : ''
			});
			this.prompt = '';
			this.resume = '';
			this.asking = false;
			this.#started(r.session?.id ?? '');
		});
}

/** The repository's own sessions, one per CLI, and adding a repository that isn't on this machine's list. */
export class RepoSession extends Calls {
	/** The model the repository's pi session starts on. */
	model = $state('');
	readonly models = $derived(piModels(this.model));
	/** Each CLI's: its live one, else its newest ended one (Resume reopens it). None outside Assistant mode. */
	readonly perKind = $derived.by(() => {
		if (!assistant()) return [];
		const mine = sessions.list.filter((s) => s.purpose === 'repo' && s.cwd === this.#path());
		return AGENTS.map((k) => {
			const of = mine.filter((s) => s.kind === k.kind);
			return { ...k, session: of.find(isLive) ?? of[0] };
		});
	});
	/** Its pi session would be a new one, on a model of the reader's choice. */
	readonly picksModel = $derived(this.perKind.some((k) => k.kind === 'pi' && !k.session));
	readonly #path: () => string;
	readonly #started: (id: string) => void;
	readonly #added: (path: string) => void;

	constructor(path: () => string, started: (id: string) => void, added: (path: string) => void) {
		super();
		this.#path = path;
		this.#started = started;
		this.#added = added;
	}

	start = (kind: string) =>
		this.act(async () => this.#started((await terminal.startTerminal({ kind, cwd: this.#path(), purpose: 'repo', model: kind === 'pi' ? this.model : '' })).session?.id ?? ''));
	resume = (id: string) =>
		this.act(async () => {
			await terminal.resumeSession({ id });
			this.#started(id);
		});
	add = (folder: string) => this.act(async () => folder && this.#added((await local.addRepo({ path: folder })).path));
	/** Asks for the folder in this computer's own dialog. */
	choose = () => this.act(async () => this.add((await local.pickFolder({})).path));
}

/** Where the phone starts a session: a repository, and one of its worktrees. */
export class Places extends Calls {
	repos = $state<LocalRepo[]>([]);
	loaded = $state(false);
	repo = $state('');
	/** The picked worktree's folder; the repository's own at first. */
	folder = $state('');
	readonly worktrees = $derived.by(() => {
		const r = this.repos.find((x) => x.path === this.repo);
		return r ? [...r.worktrees, ...r.more] : [];
	});

	pick = (repo: string) => {
		this.repo = repo;
		this.folder = this.worktrees.find((w) => w.main)?.path ?? repo;
	};

	/** Reads the repositories again; `picked`, one just added. The first pick is the one the reader was last at. */
	load = (picked = this.repo) =>
		this.act(async () => {
			this.repos = (await local.getLocal({})).repos;
			this.loaded = true;
			const repo = [picked, dock.repo].find((p) => this.repos.some((r) => r.path === p)) ?? (this.repos.length === 1 ? this.repos[0].path : '');
			if (repo !== this.repo || !this.worktrees.some((w) => w.path === this.folder)) this.pick(repo);
		});
}

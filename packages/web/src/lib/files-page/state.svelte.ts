// The Files page's behaviour, once for both layouts: the folders of an added repository or one of its worktrees, a search,
// and a file, read or edited. The address says what is open. Create it as the page starts.
import { onMount, untrack } from 'svelte';
import { beforeNavigate, goto } from '$app/navigation';
import { page } from '$app/state';
import { ConnectError } from '@connectrpc/connect';
import { files, local } from '#lib/api.ts';
import { onReturn } from '#lib/onReturn.ts';
import { activate, openNew, tabs } from '#lib/tabs.svelte.ts';
import { FileKind, SaveEnd, type FileContents, type ListFolderResponse, type SearchFilesResponse } from '../../client/anvil/v1/files_pb.ts';
import type { LocalRepo } from '../../client/anvil/v1/local_pb.ts';
import { forgetEdit, keepEdit, unsavedEdit } from './unsaved.ts';
import { parent } from './words.ts';

/** The repository or worktree opened last, for an address that names none. */
const ROOT = 'anvil.files.root';
function lastRoot() {
	try {
		return localStorage.getItem(ROOT) ?? '';
	} catch {
		return '';
	}
}
/** The reader chose Markdown's own text over its formatted view, in this browser. */
const RAW = 'anvil.files.raw';
function lastRaw() {
	try {
		return !!localStorage.getItem(RAW);
	} catch {
		return false;
	}
}
const said = (e: unknown) => ConnectError.from(e).rawMessage;

export class FilesPage {
	repos = $state.raw<LocalRepo[]>();
	/** Every folder that can be chosen, with its repository's name and its branch. */
	readonly places = $derived(
		(this.repos ?? []).flatMap((r) => [...r.worktrees, ...r.more].map((w) => ({ path: w.path, repo: r.name, branch: w.branch || w.label, main: w.main })))
	);
	#last = $state(lastRoot());
	// Not the first place: the newest is, often an agent's worktree.
	readonly root = $derived.by(() => page.url.searchParams.get('root') || (this.places.find((p) => p.path === this.#last) ?? this.places.find((p) => p.main))?.path || '');
	readonly place = $derived(this.places.find((p) => p.path === this.root));
	readonly file = $derived(page.url.searchParams.get('file') ?? '');
	/** The open folder, or the open file's. */
	readonly folder = $derived(this.file ? parent(this.file) : (page.url.searchParams.get('folder') ?? ''));
	words = $state('');
	readonly searching = $derived(!!this.words.trim());
	/** The folder that showed last, without a file. */
	#browsed = $state('');
	/** Where Back from a file leads: its folder, or, from a search, where that was typed. */
	readonly up = $derived(this.searching ? this.#browsed : this.folder);
	readonly line = $derived(Number(page.url.searchParams.get('line')) || 0);

	listed = $state.raw<ListFolderResponse>();
	/** Why the repositories, the folder or the search could not be read. */
	failed = $state('');

	/** What the last search found; while one is typed, the one before. */
	found = $state.raw<SearchFilesResponse>();

	contents = $state.raw<FileContents>();
	/** Why the file could not be read, or was not saved. */
	error = $state('');
	editing = $state(false);
	draft = $state('');
	/** The hash of the version the edit started from. */
	#from = $state('');
	saving = $state(false);
	/** The file was just saved. */
	saved = $state(false);
	/** The browser has no room for the edit: only this page has it. */
	unkept = $state(false);
	/** Save found another version on the Mac (none: the file is gone): the reader chooses. */
	conflict = $state.raw<{ now?: FileContents }>();
	/** Where the reader was going with an edit not saved: an address, or nothing for reading the file. */
	leaving = $state.raw<{ to?: string }>();
	#tab = '';

	readonly dirty = $derived(this.editing && !(this.contents && this.#from === this.contents.hash && this.draft === this.contents.text));

	constructor() {
		onMount(() => {
			local.getLocal({}).then(
				(r) => (this.repos = r.repos),
				(e) => (this.failed = said(e))
			);
			return onReturn(() => {
				if (!this.root) return;
				void this.#list(this.root, this.folder);
				if (this.file && !this.editing) void this.#read(this.root, this.file);
			});
		});
		$effect(() => {
			const { root, folder } = this;
			if (!root) return;
			untrack(() => {
				if (this.listed && this.#shown !== root) this.words = '';
				this.listed = undefined;
				void this.#list(root, folder);
				try {
					localStorage.setItem(ROOT, (this.#last = root));
				} catch {
					// The next visit opens the first repository.
				}
			});
		});
		$effect(() => {
			const { root, words } = this;
			this.found = undefined;
			if (!root || !words.trim()) return;
			const soon = setTimeout(() => void this.#search(root, words), 250);
			return () => clearTimeout(soon);
		});
		$effect.pre(() => {
			const { root, file } = this;
			untrack(() => this.#open(root, file));
			if (!file) this.#browsed = this.folder;
		});
		beforeNavigate((nav) => {
			if (!this.dirty) return;
			// The page itself goes (a sign-in that ended, a reload): the browser has the edit, and it opens with it again.
			if (nav.type === 'leave') return this.unkept ? nav.cancel() : undefined;
			const to = nav.to?.url;
			if (!to || (to.pathname === page.url.pathname && to.searchParams.get('root') === page.url.searchParams.get('root') && to.searchParams.get('file') === this.file)) return;
			nav.cancel();
			this.leaving = { to: to.pathname + to.search };
			// A computer's tab strip already shows the tab it was going to: this one stays until the reader has answered.
			this.#tab = tabs.active;
			const here = page.url.pathname + page.url.search;
			const mine = tabs.list.find((t) => t.url === here);
			if (mine) activate(mine.id);
			else openNew(here);
		});
	}

	/** The root whose folder is listed. */
	#shown = '';
	async #list(root: string, folder: string) {
		const current = () => root === this.root && folder === this.folder;
		try {
			const r = await files.listFolder({ root, path: folder });
			if (!current()) return;
			this.listed = r;
			this.#shown = root;
			this.failed = '';
		} catch (e) {
			if (current()) this.failed = said(e);
		}
	}

	async #search(root: string, words: string) {
		const current = () => root === this.root && words === this.words;
		try {
			const r = await files.searchFiles({ root, words });
			if (!current()) return;
			this.found = r;
			this.failed = '';
		} catch (e) {
			if (current()) this.failed = said(e);
		}
	}

	/** Another file is open, or none: an edit of it that was kept is taken up at once, whether the Mac answers or not. */
	#open(root: string, file: string) {
		this.contents = this.conflict = this.leaving = undefined;
		this.error = '';
		this.saved = this.unkept = false;
		const kept = root && file ? unsavedEdit(root, file) : undefined;
		this.editing = !!kept;
		this.draft = kept?.text ?? '';
		this.#from = kept?.hash ?? '';
		if (root && file) void this.#read(root, file);
	}

	async #read(root: string, file: string) {
		const current = () => root === this.root && file === this.file;
		try {
			const r = await files.readFile({ root, path: file });
			if (!current()) return;
			this.contents = r.file;
			this.error = '';
			// The Mac has the edit already: its answer to that save was lost.
			if (this.editing && r.file?.kind === FileKind.TEXT && r.file.text === this.draft) this.#stop();
		} catch (e) {
			if (current()) this.error = said(e);
		}
	}
	/** A Markdown file, which shows formatted unless `raw`. */
	readonly markdown = $derived(!!this.contents?.html);
	/** A line asked for, as from a search, is one of the text. */
	raw = $derived(!!this.file && (!!this.line || lastRaw()));
	toggleRaw = () => {
		this.raw = !this.raw;
		try {
			if (this.raw) localStorage.setItem(RAW, '1');
			else localStorage.removeItem(RAW);
		} catch {
			// The next file shows formatted.
		}
	};
	again = () => void this.#read(this.root, this.file);

	readonly editable = $derived(this.contents?.kind === FileKind.TEXT);
	edit = () => {
		if (!this.contents || !this.editable) return;
		this.draft = this.contents.text;
		this.#from = this.contents.hash;
		this.editing = true;
		this.saved = false;
	};
	typed = (text: string) => {
		this.draft = text;
		if (this.dirty) this.unkept = !keepEdit(this.root, this.file, { text, hash: this.#from });
		else forgetEdit(this.root, this.file);
	};
	#stop() {
		forgetEdit(this.root, this.file);
		this.editing = this.unkept = false;
		this.conflict = undefined;
	}

	save = () => this.#save(this.#from);
	async #save(hash: string) {
		if (this.saving) return;
		const { root, file, draft: text } = this;
		this.saving = true;
		this.error = '';
		try {
			const r = await files.saveFile({ root, path: file, hash, text });
			const done = r.end === SaveEnd.SAVED || (r.file?.kind === FileKind.TEXT && r.file.text === text);
			if (done && unsavedEdit(root, file)?.text === text) forgetEdit(root, file);
			if (root !== this.root || file !== this.file) return;
			if (!done) {
				this.conflict = { now: r.file };
				return;
			}
			this.contents = r.file;
			this.conflict = undefined;
			this.#from = r.file?.hash ?? '';
			// What was typed meanwhile is another edit, of the version just saved.
			if (this.draft !== text) return this.typed(this.draft);
			this.#stop();
			this.saved = true;
			void this.#list(root, this.folder);
		} catch (e) {
			if (root === this.root && file === this.file) this.error = `Not saved: ${said(e)}`;
		} finally {
			this.saving = false;
		}
	}

	/** Whether the reader's text can go over what is on the Mac: over a text, or where the file was. */
	readonly keepable = $derived(!this.conflict?.now || this.conflict.now.kind === FileKind.TEXT);
	/** Saves over the version that was shown, and no other: one more change asks again. */
	keepMine = () => this.#save(this.conflict?.now?.hash ?? '');
	takeTheirs = () => {
		const now = this.conflict?.now;
		this.#stop();
		this.contents = now;
		if (!now) this.error = `${this.file} was deleted on the Mac.`;
	};
	goOn = () => (this.conflict = undefined);

	/** Back to reading the file. */
	cancel = () => {
		if (this.dirty) this.leaving = {};
		else this.#stop();
	};
	stay = () => (this.leaving = undefined);
	throwAway = () => {
		const to = this.leaving?.to;
		this.leaving = undefined;
		this.#stop();
		if (!to) return;
		if (tabs.list.some((t) => t.id === this.#tab)) activate(this.#tab);
		// eslint-disable-next-line svelte/no-navigation-without-resolve -- where a link of this app was going
		void goto(to);
	};
}

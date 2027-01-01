// Local's behaviour, once for both layouts: the repositories on this machine, each with its branches and worktrees, and
// what is done to one. Create it as the page starts.
import { onMount } from 'svelte';
import { goto } from '$app/navigation';
import { page } from '$app/state';
import { ConnectError } from '@connectrpc/connect';
import { issue, local } from '#lib/api.ts';
import { loadStarred, starred, toggleStar } from '#lib/starred.svelte.ts';
import type { LocalRepo, RemotePush } from '../../client/anvil/v1/local_pb.ts';
import type { Issue } from '../../client/anvil/v1/issue_pb.ts';
import { pullPage } from './words.ts';

export class LocalPage {
	repos = $state<LocalRepo[]>([]);
	loading = $state(true);
	busy = $state(false);
	error = $state('');
	/** The folder being added. */
	folder = $state('');
	/** The add-repository form is open. */
	adding = $state(false);
	/** Each remote's answer to the last push, by repository. */
	pushed = $state<Record<string, RemotePush[]>>({});
	/** The Local PR being opened: one repository's at a time. */
	pull = $state({ head: '', base: '', title: '', body: '' });
	readonly pullReady = $derived(!this.busy && !!this.pull.head.trim() && !!this.pull.base.trim() && !!this.pull.title.trim());
	/** The repository the URL names (`?repo=<its path>`): the phone's page of one. */
	readonly path = $derived(page.url.searchParams.get('repo') ?? '');
	readonly repo = $derived(this.repos.find((r) => r.path === this.path));
	// A repository's open issues, counted: the list itself is its swimlane on the Goals board.
	#issues = $state<Issue[]>([]);

	constructor() {
		onMount(() => {
			void this.#run(async () => {});
			loadStarred().catch(this.#failed);
			issue.listIssues({}).then((r) => (this.#issues = r.issues), () => {});
		});
	}

	#failed = (e: unknown) => void (this.error = ConnectError.from(e).rawMessage);

	/** Does `work`, then shows the repositories: the ones it answers with, else read again. True when it worked. */
	async #run(work: () => Promise<LocalRepo[] | void>): Promise<boolean> {
		this.busy = true;
		this.error = '';
		try {
			const r = await work();
			this.repos = r ?? (await local.getLocal({})).repos;
			return true;
		} catch (e) {
			this.#failed(e);
			return false;
		} finally {
			this.busy = this.loading = false;
		}
	}

	refresh = () => this.#run(async () => (await local.refreshLocal({})).repos);
	openIn = (path: string) => this.#issues.filter((i) => i.cwd === path && (i.state === 'open' || i.state === 'in_progress')).length;

	starred = (path: string) => starred.paths.includes(path);
	star = (path: string) => toggleStar(path).catch(this.#failed);

	add = () =>
		this.#run(async () => {
			await local.addRepo({ path: this.folder.trim() });
			this.folder = '';
			this.adding = false;
		});
	/** The system's folder dialog (the server opens it: a page cannot learn a folder's path); the choice is added. */
	pick = () =>
		this.#run(async () => {
			const { path } = await local.pickFolder({});
			if (path) await local.addRepo({ path });
			this.adding = false;
		});
	remove = (r: LocalRepo) => this.#run(() => local.removeRepo({ path: r.path }).then(() => {}));

	/** Always sync as the reader just set it, until Anvil has answered: a refused one goes back. */
	#syncing = $state<{ path: string; always: boolean }>();
	alwaysSync = (r: LocalRepo) => (this.#syncing?.path === r.path ? this.#syncing.always : r.alwaysSync);
	setAlwaysSync = async (r: LocalRepo, always: boolean) => {
		this.#syncing = { path: r.path, always };
		await this.#run(() => local.setAlwaysSync({ path: r.path, always }).then(() => {}));
		this.#syncing = undefined;
	};
	/** Keep pull requests in Anvil, as Always sync above. */
	#keeping = $state<{ path: string; keep: boolean }>();
	keepPrs = (r: LocalRepo) => (this.#keeping?.path === r.path ? this.#keeping.keep : r.keepPrs);
	setKeepPrs = async (r: LocalRepo, keep: boolean) => {
		this.#keeping = { path: r.path, keep };
		await this.#run(() => local.setKeepPrs({ path: r.path, keep }).then(() => {}));
		this.#keeping = undefined;
	};
	/** Where a new pull request of `r` opens. */
	pullsGo = (r: LocalRepo) => (r.forgejoRepo && !this.keepPrs(r) ? `Forgejo · ${r.forgejoRepo}` : 'Local');
	/** The branches that didn't reach a remote, until this page has that remote's answer to a newer push. */
	failedPushes = (r: LocalRepo) => r.failedPushes.filter((f) => !this.pushed[r.path]?.some((p) => p.remote === f.remote));
	/** Push on request: what Always sync would send, to one remote or, with none named, to all. */
	push = (r: LocalRepo, remotes: string[]) =>
		this.#run(async () => {
			this.pushed[r.path] = (await local.pushRepo({ path: r.path, remotes })).results;
		});

	/** An empty form for a Local PR of `r`: its first branch in a worktree of its own, into its default branch. */
	startPull(r: LocalRepo) {
		const head = r.worktrees.find((w) => !w.main && w.branch)?.branch ?? '';
		this.pull = { head, base: r.defaultBranch.replace(/^[^/]+\//, ''), title: '', body: '' };
	}
	createPull = (r: LocalRepo) =>
		this.#run(async () => {
			const made = await local.createLocalPr({ path: r.path, ...this.pull });
			// eslint-disable-next-line svelte/no-navigation-without-resolve -- pullPage() resolves the route; only the query differs
			await goto(pullPage(made.path, made.number));
		});
}

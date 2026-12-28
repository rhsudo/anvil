// A local review's page (G14, the donor's LocalWorkspace), written once for both layouts (Desktop.svelte, Phone.svelte):
// one worktree read like a PR, through the same tabs (../pr/tabs.svelte.ts), with what it compares (six modes, as
// Plannotator offers them). Files that change on disk are announced, never re-rendered under the reader.
import { untrack } from 'svelte';
import { goto } from '$app/navigation';
import { resolve } from '$app/paths';
import { page } from '$app/state';
import { local } from '#lib/api.ts';
import { phoneWindow } from '#lib/phone.svelte.ts';
import { Tabbed } from '#lib/pr/tabs.svelte.ts';
import type { PrRef } from '#lib/review.svelte.ts';
import type { GetBasesResponse } from '../../client/anvil/v1/local_pb.ts';

/** Create it as the page starts. It outlives a change of layout. */
export class LocalReview extends Tabbed {
	readonly #refresh: () => void;
	readonly workspace = $derived.by(() => this.prRef.local!);
	/** The folder `detail` was read from. */
	#read = $state('');
	bases = $state<GetBasesResponse>();
	/** The state on disk the review was read at, and the latest one seen. */
	updatedAt = $state('');
	#seen = $state('');
	readonly changedOnDisk = $derived.by(() => !!this.updatedAt && !!this.#seen && this.#seen !== this.updatedAt);

	/** Changes is the default (the reader, 2026-12-13; it was the Workbench, goal port-chase fact 1): no `tab`, or one this
	 * page doesn't know. A phone has no Workbench. */
	readonly tab = $derived.by(() => this.named ?? (page.url.searchParams.get('tab') === 'workbench' && !phoneWindow() ? 'workbench' : 'changes'));
	readonly tabs = $derived.by(() => this.shared);

	readonly mode = $derived.by(() => this.bases?.modes.find((m) => m.id === this.workspace.mode) ?? this.bases?.modes[0]);
	readonly modes = $derived.by(() => (this.bases?.modes ?? []).map((m) => ({ value: m.id, label: m.label, title: m.description })));
	/** The bases to compare against: the default branch, then branches and recent commits, and an unlisted one in the URL. */
	readonly baseOptions = $derived.by(() => {
		const { bases, workspace } = this;
		return [
			{ value: '', label: `${bases?.defaultBranch || 'default branch'} (default)` },
			...(bases?.branches ?? []).map((b) => ({ value: b, label: b, group: 'Branches' })),
			...(bases?.commits ?? []).map((c) => ({ value: c.sha, label: `${c.sha.slice(0, 7)} ${c.subject}`, group: 'Commits' })),
			...(workspace.base && !bases?.branches.includes(workspace.base) && !bases?.commits.some((c) => c.sha === workspace.base) ? [{ value: workspace.base, label: workspace.base }] : [])
		];
	});
	readonly title = $derived.by(() => this.p?.title ?? this.bases?.subject ?? 'Local review');
	/** The branch read, once it is this folder's: on a switch the last folder's is held until the load clears it. */
	readonly branch = $derived.by(() => (this.#read === this.workspace.path ? (this.p?.headBranch ?? '') : ''));

	constructor() {
		/** Bumped by Refresh: the same review read again. */
		let version = $state(0);
		// Keyed by a string, so a tab switch (same review, new query) keeps the same object and nothing reloads.
		const key = $derived.by(() => {
			const q = page.url.searchParams;
			return JSON.stringify([q.get('path') ?? '', q.get('mode') ?? 'all', q.get('base') ?? '', version]);
		});
		const at = $derived.by(() => {
			const [path, mode, base] = JSON.parse(key) as string[];
			// eslint-disable-next-line svelte/prefer-svelte-reactivity -- built once for a link, never reactive
			const q = new URLSearchParams({ path, mode, base });
			return { prRef: { owner: '', repo: '', index: 0, local: { path, mode, base } } satisfies PrRef, href: `${resolve('/local/review')}?${q}&` };
		});
		super(() => at);
		this.#refresh = () => void version++;
		// Looks at the disk every minute, and when the reader is back (`back`), as the donor did.
		$effect(() => {
			const every = setInterval(this.#check, 60_000);
			return () => clearInterval(every);
		});
	}

	protected load() {
		const ref = this.prRef;
		let current = true;
		const stop = this.read(() => (this.#read = ref.local?.path ?? ''));
		local
			.getFingerprint({ local: ref.local })
			.then((f) => current && (this.updatedAt = this.#seen = f.fingerprint))
			.catch(() => {});
		local
			.getBases({ local: ref.local })
			.then((b) => current && (this.bases = b))
			.catch(() => {});
		return () => {
			current = false;
			stop();
		};
	}

	readonly #check = () => {
		const ref = untrack(() => this.prRef);
		local
			.getFingerprint({ local: ref.local })
			.then((f) => ref === this.prRef && (this.#seen = f.fingerprint))
			.catch(() => {});
	};
	protected override back() {
		super.back();
		this.#check();
	}
	readonly refresh = () => this.#refresh();

	/** The desktop's links: what is open in the other tabs stays in the address. */
	readonly href = (change: Record<string, string>) => {
		// eslint-disable-next-line svelte/prefer-svelte-reactivity -- a one-off copy to build a link, never reactive
		const next = new URLSearchParams(page.url.search);
		for (const [k, v] of Object.entries(change)) {
			if (v) next.set(k, v);
			else next.delete(k);
		}
		return `${resolve('/local/review')}?${next}`;
	};
	// eslint-disable-next-line svelte/no-navigation-without-resolve -- href() resolves the route; only the query differs
	readonly go = (change: Record<string, string>) => goto(this.href(change), { reset: false });
	/** Compares something else. */
	readonly compare = (change: { mode: string } | { base: string }) => this.go({ ...change, commit: '' });
}

<!--
	One itsaplan issue: its key, title and description, column and assignee, subtasks, checklists, linked docs, and its
	feed of comments and changes, newest first. Refetched when it changes in itsaplan (WatchItsaplan). The reader moves
	it to another column, comments, or sets up a goal on it: Anvil records its own issue for it (once) in the
	repository linked to its project, and opens that issue, where the goal is set up as for any.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { goto } from '$app/navigation';
	import { Banner, Badge, PaneTitle, Toolbar, btn, input, textarea } from '@anvil/design-system';
	import { fences } from '#lib/diagrams/fences.ts';
	import { itsaplan as api } from '#lib/api.ts';
	import { reason, watchItsaplan } from '#lib/itsaplan.svelte.ts';
	import type { GetItsaplanIssueResponse } from '../../../client/anvil/v1/itsaplan_pb.ts';

	// A link whose id isn't a number names nothing (BigInt would throw).
	const raw = $derived(page.url.searchParams.get('id') ?? '');
	const id = $derived(/^\d+$/.test(raw) ? BigInt(raw) : 0n);
	let got = $state<GetItsaplanIssueResponse>();
	let error = $state('');

	/** `keep`: after an action, its refusal stays shown through the reload. */
	async function load(id: bigint, keep = false) {
		try {
			got = await api.getItsaplanIssue({ id });
			if (!keep) error = '';
		} catch (e) {
			error = reason(e);
		}
	}
	$effect(() => {
		if (!id) return;
		void load(id);
		const stop = new AbortController();
		void watchItsaplan([`issue:${id}`], () => void load(id), stop.signal);
		return () => stop.abort();
	});
	const project = $derived(got?.project?.ref ?? '');

	let comment = $state('');
	let busy = $state('');
	/** One write at a time; itsaplan's refusal shows as the page's error, and the issue is read again either way. */
	async function act(what: string, call: () => Promise<unknown>) {
		busy = what;
		error = '';
		try {
			await call();
			return true;
		} catch (e) {
			error = reason(e);
			return false;
		} finally {
			busy = '';
			void load(id, true);
		}
	}
	const send = async () => {
		if (await act('Commenting', () => api.commentItsaplanIssue({ id, body: comment }))) comment = '';
	};
	const move = (column: string) => act('Moving', () => api.moveItsaplanIssue({ id, columnId: BigInt(column) }));
	async function setUp() {
		busy = 'Opening';
		error = '';
		try {
			const r = await api.trackItsaplanIssue({ id });
			await goto(resolve(`/local/issue?id=${encodeURIComponent(r.issue?.id ?? '')}`));
		} catch (e) {
			error = reason(e);
		} finally {
			busy = '';
		}
	}
	const when = (ms: bigint) => (ms ? new Date(Number(ms)).toLocaleString() : '');
</script>

<svelte:head><title>{got?.issue?.identifier ?? 'Issue'} · itsaplan · Anvil</title></svelte:head>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title={got?.issue?.title ?? 'Issue'} sub={got?.issue?.identifier ?? ''}>
		{#if got?.project}
			<a class="font-sans text-[12px] text-muted-foreground hover:underline" href="{resolve('/itsaplan/project')}?key={encodeURIComponent(project)}">{got.project.name}</a>
			<button type="button" class={btn()} disabled={!!busy} onclick={setUp}>Set up goal</button>
		{/if}
	</Toolbar>
	<div class="min-h-0 overflow-y-auto">
		{#if error}<Banner tone="danger" icon="alert">{error}</Banner>{/if}
		{#if !id}<Banner tone="danger" icon="alert">This link names no itsaplan issue.</Banner>{/if}
		{#if got}
			<div class="flex flex-wrap items-center gap-2 border-b border-[var(--ds-line)] px-6 py-2 font-sans text-[12px] text-muted-foreground">
				<Badge tone="info">{got.column}</Badge>
				<label class="flex items-center gap-1.5"
					>Move to
					<select class="{input} w-auto" aria-label="Column" disabled={!!busy} value={String(got.issue?.columnId ?? '')} onchange={(e) => move(e.currentTarget.value)}>
						{#each got.columns as c (c.id)}<option value={String(c.id)}>{c.name}</option>{/each}
					</select>
				</label>
				{#if busy}<span role="status">{busy}…</span>{/if}
				<span data-testid="assignee">{got.issue?.assignee ? `Assigned to ${got.issue.assignee}` : 'Unassigned'}</span>
			</div>
			<div {@attach fences} class="anvil-markdown px-6 py-4" data-testid="description">
				<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
				{@html got.descriptionHtml}
			</div>
			{#if got.subtasks.length}
				<section aria-label="Subtasks">
					<PaneTitle title="Subtasks" count={got.subtasks.length} />
					<ul class="m-0 list-none p-0">
						{#each got.subtasks as s (s.id)}
							<li class="border-b border-[var(--ds-line)]">
								<a class="flex gap-2 px-6 py-1.5 font-sans text-[13px] text-foreground hover:bg-muted" href="{resolve('/itsaplan/issue')}?id={s.id}"
									><span class="font-mono text-[12px] text-muted-foreground">{s.identifier}</span>{s.title}</a
								>
							</li>
						{/each}
					</ul>
				</section>
			{/if}
			{#each got.checklists as list, n (n)}
				<section aria-label={list.title}>
					<PaneTitle title={list.title} count={list.items.length} />
					<ul class="m-0 list-none px-6 py-2">
						{#each list.items as item, k (k)}
							<li class="flex items-center gap-2 py-0.5 font-sans text-[13px]">
								<input type="checkbox" checked={item.done} disabled aria-label={item.content} />{item.content}
							</li>
						{/each}
					</ul>
				</section>
			{/each}
			{#if got.documents.length}
				<section aria-label="Linked docs">
					<PaneTitle title="Docs" count={got.documents.length} />
					<ul class="m-0 list-none p-0">
						{#each got.documents as d (d.id)}
							<li class="border-b border-[var(--ds-line)]">
								<a class="block px-6 py-1.5 font-sans text-[13px] text-foreground hover:bg-muted" href="{resolve('/itsaplan/doc')}?project={encodeURIComponent(project)}&id={d.id}">{d.title}</a>
							</li>
						{/each}
					</ul>
				</section>
			{/if}
			<section aria-label="Activity">
				<PaneTitle title="Activity" count={got.feed.length} />
				<form
					class="flex flex-col gap-2 border-b border-[var(--ds-line)] px-6 py-3"
					onsubmit={(e) => {
						e.preventDefault();
						void send();
					}}
				>
					<textarea class={textarea} aria-label="Comment" placeholder="Comment on itsaplan, as you. Markdown." bind:value={comment}></textarea>
					<button type="submit" class="{btn('primary')} self-start" disabled={!!busy || !comment.trim()}>Comment</button>
				</form>
				<ol class="m-0 list-none p-0">
					{#each got.feed as f, n (n)}
						<li class="border-b border-[var(--ds-line)] px-6 py-2" data-testid="feed-entry">
							<p class="m-0 font-sans text-[12px] text-muted-foreground">{f.author} · {when(f.atMs)}</p>
							{#if f.kind === 'comment'}
								<div {@attach fences} class="anvil-markdown">
									<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
									{@html f.html}
								</div>
							{:else}
								<p class="m-0 font-sans text-[13px]">{f.text}</p>
							{/if}
						</li>
					{/each}
				</ol>
			</section>
		{/if}
	</div>
</div>

<script lang="ts">
	// The donor's PR page (components/PrSummary.tsx) with its Changes tab (PrChangesView.tsx). Other tabs come with
	// later groups. Opening the page marks the PR read.
	import { page } from '$app/state';
	import { ConnectError } from '@connectrpc/connect';
	import { pr } from '#lib/api.ts';
	import { appearance, saveAppearance, type Layout } from '#lib/diff.svelte.ts';
	import { field, ghost } from '#lib/ui.ts';
	import ChangesDiff from '#lib/ChangesDiff.svelte';
	import DiffFileHeader from '#lib/DiffFileHeader.svelte';
	import type { GetPrResponse } from '../../../../../client/anvil/v1/pr_pb.ts';

	const prRef = $derived({
		owner: page.params.owner ?? '',
		repo: page.params.repo ?? '',
		index: Number(page.params.index)
	});
	let detail = $state<GetPrResponse>();
	let error = $state('');
	let filter = $state('');

	$effect(() => {
		const ref = prRef;
		let current = true;
		detail = undefined;
		error = '';
		pr.getPr({ pr: ref })
			.then((r) => current && (detail = r))
			.catch((e) => current && (error = ConnectError.from(e).rawMessage));
		return () => (current = false);
	});

	const p = $derived(detail?.pr);
	const files = $derived(detail?.files ?? []);
	const shown = $derived(files.filter((f) => f.path.toLowerCase().includes(filter.trim().toLowerCase())));
	const prState = $derived(p ? (p.merged ? 'merged' : p.isDraft && p.state === 'open' ? 'draft' : p.state) : '');
	const stateTone: Record<string, string> = {
		open: 'bg-emerald-600 text-white',
		draft: 'bg-muted text-muted-foreground',
		merged: 'bg-violet-600 text-white',
		closed: 'bg-destructive text-white'
	};
	const anchor = (path: string) => `file-${encodeURIComponent(path)}`;

	function choose(layout: Layout) {
		appearance.layout = layout;
		saveAppearance();
	}
	function toggleWrap() {
		appearance.wrap = !appearance.wrap;
		saveAppearance();
	}
	const pressed = 'aria-pressed:bg-accent aria-pressed:text-accent-foreground aria-pressed:font-medium';
</script>

<svelte:head><title>{p ? `${p.title} · #${p.number}` : 'Pull request'} · Anvil</title></svelte:head>

{#if error}
	<p class="rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-destructive" role="alert">{error}</p>
{:else if !p}
	<p class="text-muted-foreground" role="status">Loading pull request…</p>
{:else}
	<header class="mb-4">
		<h1 class="text-xl font-semibold tracking-tight">{p.title}</h1>
		<div class="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-[length:var(--type-control)] text-muted-foreground">
			<span class="rounded-full px-2 py-0.5 text-[length:var(--type-caption)] font-medium {stateTone[prState] ?? ''}" data-testid="pr-state"
				>{prState}</span
			>
			<span>{p.repo} #{p.number}</span>
			<span>by {p.author}</span>
			<span>updated {new Date(p.updatedAt).toLocaleString()}</span>
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR on Forgejo, not an app route -->
			<a href={p.url} target="_blank" rel="noreferrer" class="ml-auto hover:text-foreground hover:underline">Open in Forgejo ↗</a>
		</div>
	</header>

	{#if detail?.diffWarning}
		<p class="mb-3 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-amber-700 dark:text-amber-400" role="status">
			{detail.diffWarning}
		</p>
	{/if}

	<nav class="mb-3 flex items-center gap-4 border-b" aria-label="Pull request">
		<span class="-mb-px border-b-2 border-primary pb-2 text-[length:var(--type-control)] font-medium" aria-current="page"
			>Changes <span class="text-muted-foreground">{files.length}</span></span
		>
	</nav>

	<div class="mb-3 flex items-center gap-2">
		<span class="text-[length:var(--type-caption)] text-muted-foreground"
			>{files.length} {files.length === 1 ? 'file' : 'files'} · <span class="text-[color:var(--code-added)]"
				>+{p.additions}</span
			>
			<span class="text-[color:var(--code-deleted)]">−{p.deletions}</span></span
		>
		<div class="ml-auto flex items-center gap-1" role="group" aria-label="Layout">
			<button type="button" class="{ghost} {pressed}" aria-pressed={appearance.layout === 'unified'} onclick={() => choose('unified')}
				>Unified</button
			>
			<button type="button" class="{ghost} {pressed}" aria-pressed={appearance.layout === 'split'} onclick={() => choose('split')}
				>Split</button
			>
			<button type="button" class="{ghost} {pressed}" aria-pressed={appearance.wrap} onclick={toggleWrap}>Wrap</button>
		</div>
	</div>

	<div class="grid grid-cols-[16rem_minmax(0,1fr)] items-start gap-4">
		<aside class="sticky top-4 flex max-h-[calc(100vh-2rem)] flex-col gap-2">
			<input class={field} type="search" placeholder="Find a file" aria-label="Find a file" bind:value={filter} />
			<ul class="overflow-y-auto text-[length:var(--type-caption)]" data-testid="file-list">
				{#each shown as f (f.path)}
					<li>
						<a
							href="#{anchor(f.path)}"
							class="flex items-center gap-2 rounded px-2 py-1 hover:bg-accent"
							title={f.previousPath ? `${f.previousPath} → ${f.path}` : f.path}
						>
							<span class="min-w-0 flex-1 truncate">{f.path}</span>
							<span class="tabular-nums text-emerald-700 dark:text-emerald-400">+{f.additions}</span>
							<span class="tabular-nums text-destructive">−{f.deletions}</span>
						</a>
					</li>
				{:else}
					<li class="px-2 py-1 text-muted-foreground">No files match.</li>
				{/each}
			</ul>
		</aside>
		<div class="flex min-w-0 flex-col gap-4">
			{#each shown as f (f.path)}
				<section id={anchor(f.path)} class="scroll-mt-4 overflow-clip rounded-md border border-black/40" aria-label={f.path}>
					<DiffFileHeader file={f} />
					<ChangesDiff {prRef} file={f} />
				</section>
			{/each}
		</div>
	</div>
{/if}

<!-- Pair on the phone: a repository's conversation, the same one as in the computer's pane (PairPane). Without a repository,
     the list to pick one from. -->
<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { EmptyState, Icon, PhoneRow, PhoneSelect, PhoneSheet, phone } from '@anvil/design-system';
	import { mode, pairAvailable } from './mode.svelte.ts';
	import { PairChat } from './pairChat.svelte.ts';
	import PhoneChat from './PhoneChat.svelte';
	import TopBar from './shell/TopBar.svelte';
	import { Places } from './terminal/newSession.svelte.ts';
	import { folderName } from './terminals.svelte.ts';

	let { repo }: { repo: string } = $props();

	// Its page makes a new one for another repository.
	// svelte-ignore state_referenced_locally
	const pair = new PairChat(repo);
	const { done, opened } = $derived(pair);
	const places = new Places();
	let menu = $state(false);

	const page = (path: string) => `${resolve('/sessions')}?pair=${encodeURIComponent(path)}`;
	// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query differs
	const pick = (path: string) => goto(page(path), { replaceState: true });

	onMount(() => void places.load());
	$effect(() => {
		if (!repo && places.repos.length === 1) void pick(places.repos[0].path);
	});
	const alert = 'flex-none border-b border-border px-4 py-2 font-sans text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
</script>

{#if !pairAvailable()}
	{#if mode.known}<EmptyState title="Pair is hidden in Quiet mode." text="Its conversations are kept, and show again in Pair and Assistant mode." />{/if}
{:else if !repo}
	<div class="h-full overflow-y-auto">
		{#if places.error}<p role="alert" class={alert}>{places.error}</p>{/if}
		{#if places.repos.length}<div class={phone.caption}><h2 class={phone.heading}>Ask about which repository?</h2></div>{/if}
		{#each places.repos as r (r.path)}
			<PhoneRow title={r.name} sub={r.path} href={page(r.path)} />
		{:else}
			{#if places.loaded}<EmptyState title="No repository yet" text="Pair answers about a repository. Add one with New session, on the Sessions tab." />{/if}
		{/each}
	</div>
{:else}
	<TopBar sub={[folderName(repo), pair.model].filter(Boolean).join(' · ')}>
		<button type="button" class={phone.iconBtn} aria-label="Pair menu" aria-haspopup="dialog" onclick={() => (menu = true)}><Icon name="more" size={22} /></button>
	</TopBar>
	<section class="flex h-full min-h-0 flex-col" aria-label="Pair" data-testid="pair-pane">
		{#each pair.errors as error, i (i)}<p role="alert" class={alert}>{error}</p>{/each}
		{#if opened}
			{#key opened.key}
				<PhoneChat label="Ask about your code" chatId={opened.chatId} onsend={pair.ask} onstop={pair.stop} onrunning={pair.onrunning} answered={done?.id}>
					{#snippet after()}
						{#if done?.sources.length}
							<details class="flex-none border-t border-border" data-testid="pair-sources">
								<summary class="cursor-pointer text-[14px] font-[550]">Sources ({done.sources.length})</summary>
								<ol class="max-h-[40vh] overflow-y-auto">
									{#each done.sources as source, i (i)}
										<li>
											<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a cited page on the web, outside Anvil -->
											<a href={source.url} target="_blank" rel="noreferrer" class="flex min-h-11 flex-col justify-center py-1.5"
												><span class="text-ring underline underline-offset-2 [overflow-wrap:anywhere]">{source.title || source.url}</span><span class="truncate font-mono text-[12px] text-muted-foreground">{source.url}</span></a
											>
										</li>
									{/each}
								</ol>
							</details>
						{/if}
						{#if done?.unsourced}<span data-testid="pair-unsourced" class="flex-none self-start rounded-full border border-[var(--ds-warning)] px-2 text-[13px] text-[var(--ds-warning)]">Unsourced</span>{/if}
					{/snippet}
				</PhoneChat>
			{/key}
		{:else if pair.errors.length}
			<div class="px-4 pt-3"><button type="button" class={phone.btn()} onclick={pair.start}>Try again</button></div>
		{:else}
			<p role="status" class="{phone.heading} px-4 py-8 text-center">Opening the chat…</p>
		{/if}
	</section>
	<PhoneSheet title="Pair" flush bind:open={menu}>
		{#if places.repos.length > 1}
			<PhoneSelect label="Repository" bind:value={() => repo, (path) => void pick(path)} options={places.repos.map((r) => ({ value: r.path, label: r.name }))} />
		{/if}
		<PhoneSelect label="Model" bind:value={pair.model} options={pair.models} disabled={pair.busy || !pair.models.length} onchange={(m: string) => void pair.open(m)} />
		<div class="{phone.btns} px-4 pt-3">
			<button
				type="button"
				class={phone.btn('danger')}
				disabled={pair.busy || pair.state.clearing || !opened}
				onclick={() => {
					menu = false;
					void pair.clear();
				}}>Clear the conversation</button
			>
		</div>
	</PhoneSheet>
{/if}

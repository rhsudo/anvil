<script lang="ts">
	// The storybook shell: a header with its sections, then the chosen one. The screens live in Anvil itself.
	import ComponentStories from './stories/ComponentStories.svelte';
	import MobileStories from './stories/MobileStories.svelte';
	import TokenStories from './stories/TokenStories.svelte';

	let tab = $state<'components' | 'mobile' | 'tokens'>('components');
	// Anvil is dark only: index.html sets the class.

	const tabs = [
		{ id: 'components' as const, label: 'Components' },
		{ id: 'mobile' as const, label: 'Mobile' },
		{ id: 'tokens' as const, label: 'Tokens' }
	];
</script>

<div class="flex h-dvh flex-col overflow-hidden bg-background text-foreground">
	<header class="flex h-[var(--ds-tool-h)] flex-none items-center gap-3 border-b border-border bg-[var(--ds-panel)] px-3">
		<h1 class="m-0 font-sans text-[15px] font-semibold">Anvil design system</h1>
		<span class="font-mono text-[12px] text-muted-foreground">Tailwind v4 · Svelte 5</span>
		<nav class="ml-auto flex items-center gap-1" aria-label="Storybook sections">
			{#each tabs as entry (entry.id)}
				<button
					type="button"
					class="h-[26px] rounded-[var(--ds-radius)] border px-2.5 font-sans text-[12px] font-medium {tab === entry.id
						? 'border-primary bg-primary text-primary-foreground'
						: 'border-border bg-card text-foreground hover:bg-muted'}"
					aria-pressed={tab === entry.id}
					onclick={() => (tab = entry.id)}>{entry.label}</button
				>
			{/each}
		</nav>
	</header>

	{#if tab === 'components'}
		<div class="min-h-0 flex-1 overflow-y-auto px-6 py-6">
			<div class="mx-auto flex max-w-[1100px] flex-col gap-8">
				<ComponentStories />
			</div>
		</div>
	{:else if tab === 'mobile'}
		<div class="min-h-0 flex-1 overflow-y-auto px-6 py-6">
			<div class="mx-auto flex max-w-[1100px] flex-col gap-8">
				<MobileStories />
			</div>
		</div>
	{:else}
		<div class="min-h-0 flex-1 overflow-y-auto px-6 py-6">
			<div class="mx-auto flex max-w-[1100px] flex-col gap-8">
				<TokenStories />
			</div>
		</div>
	{/if}
</div>

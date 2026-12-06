<script lang="ts">
	// The storybook shell: a header with the three sections and a theme switch, then the chosen section. It is its own
	// window, so a screen story can fill the frame exactly as it does in Anvil.
	import ComponentStories from './stories/ComponentStories.svelte';
	import ScreenStories from './stories/ScreenStories.svelte';
	import TokenStories from './stories/TokenStories.svelte';

	let tab = $state<'components' | 'screens' | 'tokens'>('components');
	let screen = $state('overview');
	// Anvil is dark only: index.html sets the class.

	const tabs = [
		{ id: 'components' as const, label: 'Components' },
		{ id: 'screens' as const, label: 'Screens' },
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
					class="h-[26px] rounded-[var(--ds-radius)] border px-2.5 font-mono text-[10.5px] font-medium uppercase tracking-[.06em] {tab === entry.id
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
				<ComponentStories onOpenPr={() => (tab = 'screens')} onNavigate={(id: string) => ((screen = id), (tab = 'screens'))} />
			</div>
		</div>
	{:else if tab === 'screens'}
		<div class="min-h-0 flex-1">
			<ScreenStories bind:screen />
		</div>
	{:else}
		<div class="min-h-0 flex-1 overflow-y-auto px-6 py-6">
			<div class="mx-auto flex max-w-[1100px] flex-col gap-8">
				<TokenStories />
			</div>
		</div>
	{/if}
</div>

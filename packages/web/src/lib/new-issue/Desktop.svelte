<!-- New issue on a computer: Local's form in a repository, or New issue's own page. Its behaviour is state.svelte.ts's. -->
<script lang="ts">
	import { btn, press, SegmentedControl, SelectField, TextField } from '@anvil/design-system';
	import Editor from '#lib/Editor.svelte';
	import { assistant } from '#lib/mode.svelte.ts';
	import PiModel from '#lib/PiModel.svelte';
	import { TYPES, type NewIssue } from './state.svelte.ts';

	let { form, oncancel }: { form: NewIssue; oncancel?: () => void } = $props();
</script>

<div class="flex flex-col gap-2" role="form" aria-label="New issue">
	{#if form.repos.length}<SelectField label="Repository" bind:value={form.cwd} options={form.repos} />{/if}
	<SegmentedControl items={TYPES} bind:value={form.type} label="Type" />
	<TextField bind:value={form.title} label="Title" placeholder={assistant() ? 'Only for Save as written: an agent writes its own.' : 'The issue\'s title.'} />
	<Editor bind:value={form.words} label="The problem" placeholder={form.placeholder} />
	{#if assistant()}
		<p class="text-[length:var(--type-caption)] text-muted-foreground">
			Runs in {form.cwd || 'the repository'} with Anvil's own setup for the CLI (its issue skill and MCP tools). Nothing is saved or filed until you decide.
		</p>
	{/if}
	{#if form.error}<p role="alert" class="text-[var(--ds-danger)]">{form.error}</p>{/if}
	<div class="flex flex-wrap items-center gap-2">
		{#if assistant()}
			<button type="button" class={btn(form.starter.cli === 'claude' ? 'primary' : 'default')} disabled={!form.ready} onclick={press(() => form.start('claude'))}>Start with {form.starter.label('claude')}</button>
			<button type="button" class={btn(form.starter.cli === 'pi' ? 'primary' : 'default')} disabled={!form.ready} onclick={press(() => form.start('pi'))}>Start with pi</button>
			<PiModel bind:value={form.starter.piModel} disabled={form.busy} />
		{/if}
		<button type="button" class={btn(assistant() ? 'default' : 'primary')} disabled={!form.ready || !form.title.trim()} onclick={press(form.save)}>Save as written</button>
		{#if oncancel}<button type="button" class={btn('ghost')} onclick={oncancel}>Cancel</button>{/if}
	</div>
</div>

<!-- New issue on a phone: one box for the words, one button for the agent. Its behaviour is state.svelte.ts's. -->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { PhoneSelect, PhoneTextField, phone, press } from '@anvil/design-system';
	import { assistant } from '#lib/mode.svelte.ts';
	import { TYPES, type NewIssue } from './state.svelte.ts';

	let { form }: { form: NewIssue } = $props();

	/** What the agent does with each type. */
	const WHAT: Record<string, string> = {
		bug: 'An agent writes the issue and asks only what’s missing.',
		work: 'An agent writes the issue, then checks its size with you.',
		idea: 'An agent asks you one question at a time.'
	};
	const quiet = 'font-sans text-[14px] leading-[1.5] text-muted-foreground';
</script>

<div class="flex h-full flex-col" role="form" aria-label="New issue">
	<div class="min-h-0 flex-1 overflow-y-auto">
		<PhoneSelect label="Repository" bind:value={form.cwd} options={form.repos} />
		<div class="{phone.btns} border-b border-border px-4 py-3" role="group" aria-label="Type">
			{#each TYPES as t (t.id)}
				<button type="button" class={phone.btn(form.type === t.id ? 'primary' : 'default', true)} aria-pressed={form.type === t.id} onclick={() => (form.type = t.id)}>{t.label}</button>
			{/each}
		</div>
		<PhoneTextField label="The problem" help="Saved as written, its first line is the title." placeholder={form.placeholder} multiline bind:value={form.words} />
		{#if assistant()}
			<PhoneSelect label="Agent" bind:value={form.starter.choice} options={form.starter.choices} />
			<p class="{quiet} px-4 py-3">{WHAT[form.type]} Nothing is saved until you approve it.</p>
		{/if}
	</div>
	<div class={phone.foot}>
		{#if form.error}<p role="alert" class="pb-2.5 font-sans text-[14px] text-[var(--ds-danger)]">{form.error}</p>{/if}
		{#if form.done}
			<div role="status" class="flex items-center gap-3 pb-2.5">
				{#if 'session' in form.done}
					<p class="{quiet} flex-1">Started. Its draft comes to your Inbox; its questions are in its session.</p>
					<a class={phone.btn('default', true)} href="{resolve('/local/terminal')}?id={encodeURIComponent(form.done.session)}">Open session</a>
				{:else}
					<p class="{quiet} min-w-0 flex-1 [overflow-wrap:anywhere]">Saved: {form.done.title}</p>
					<a class={phone.btn('default', true)} href="{resolve('/local/issue')}?id={encodeURIComponent(form.done.issue)}">Open issue</a>
				{/if}
			</div>
		{/if}
		<div class={phone.btns}>
			<button type="button" class={phone.btn(assistant() ? 'default' : 'primary')} disabled={!form.ready} onclick={press(form.save)}>Save as written</button>
			{#if assistant()}<button type="button" class={phone.btn('primary')} disabled={!form.ready} onclick={press(() => form.start())}>{form.type === 'idea' ? 'Start the interview' : 'Write it up'}</button>{/if}
		</div>
	</div>
</div>

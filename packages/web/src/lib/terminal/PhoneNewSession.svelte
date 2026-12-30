<!-- New session on the phone, in a sheet: a session in a repository or one of its worktrees, or the repository's own. The
     computer's are NewTerminal and the console. -->
<script lang="ts">
	import { untrack } from 'svelte';
	import { PhoneRow, PhoneSelect, PhoneSheet, PhoneTextField, phone, press } from '@anvil/design-system';
	import { loadAi } from '#lib/ai.svelte.ts';
	import { isLive, stateLabel } from '#lib/consoleLayout.ts';
	import { short } from '#lib/duration.ts';
	import { showInDock } from '#lib/terminals.svelte.ts';
	import { NewSession, Places, RepoSession } from './newSession.svelte.ts';

	/** `at`: the repository it is opened for, picked first. */
	let { open = $bindable(false), at }: { open?: boolean; at?: string } = $props();

	function started(id: string) {
		open = false;
		if (id) showInDock(id);
	}
	const places = new Places();
	const form = new NewSession(() => places.folder, started);
	const own = new RepoSession(
		() => places.repo,
		started,
		(added) => void places.load(added)
	);
	let folder = $state('');
	const busy = $derived(form.busy || own.busy);
	const error = $derived(form.error || own.error || places.error);

	$effect(() => {
		if (!open) return;
		// What failed the last time it was open is over.
		form.error = own.error = '';
		untrack(() => void places.load(at));
		void loadAi();
	});
</script>

<PhoneSheet title="New session" flush bind:open>
	{#if error}<p role="alert" class="px-4 pb-2 text-[14px] text-[var(--ds-danger)]">{error}</p>{/if}
	{#if places.loaded && !places.repos.length}
		<!-- A path: as an address, the phone's keyboard neither corrects it nor starts it with a capital. -->
		<PhoneTextField label="Repository folder" help="A session runs in a repository. Type its full path on the computer Anvil runs on." type="url" autocomplete="off" bind:value={folder} />
		<div class="{phone.btns} px-4 pt-3">
			<button type="button" class={phone.btn('primary')} disabled={busy || !folder.trim()} onclick={press(() => own.add(folder.trim()))}>Add repository</button>
		</div>
	{:else if places.loaded}
		<PhoneSelect
			label="Repository"
			bind:value={() => places.repo, places.pick}
			options={[...(places.repo ? [] : [{ value: '', label: 'Choose…', disabled: true }]), ...places.repos.map((r) => ({ value: r.path, label: r.name }))]}
		/>
		{#if places.worktrees.length > 1}
			<PhoneSelect label="Worktree" bind:value={places.folder} options={places.worktrees.map((w) => ({ value: w.path, label: w.branch || w.label }))} />
		{/if}
		{#if form.kinds.length > 1}
			<div class="{phone.btns} border-b border-border px-4 py-3" role="group" aria-label="Run">
				{#each form.kinds as k (k.kind)}
					<button type="button" class={phone.btn(form.kind === k.kind ? 'primary' : 'default', true)} aria-pressed={form.kind === k.kind} onclick={() => form.pick(k.kind)}>{k.label}</button>
				{/each}
			</div>
		{/if}
		{#if form.picksModel}<PhoneSelect label="pi model" bind:value={form.starter.piModel} options={form.models} />{/if}
		{#if form.kind !== 'shell'}
			{#if form.asking}
				<PhoneTextField label="Resume a conversation" help="Its id, from your own setup. Leave it empty to start a new one." type="url" autocomplete="off" bind:value={form.resume} />
			{/if}
			{#if !form.resume.trim()}
				<PhoneTextField label="First prompt" placeholder="Optional: what should it do? You can keep talking to it afterwards." multiline bind:value={form.prompt} />
			{/if}
		{/if}
		<div class="{phone.btns} px-4 py-3">
			{#if form.kind !== 'shell' && !form.asking}<button type="button" class={phone.btn()} onclick={() => (form.asking = true)}>Resume by id…</button>{/if}
			<button type="button" class={phone.btn('primary')} disabled={busy || !places.folder} onclick={press(form.start)}>{form.kind === 'shell' ? 'Start a shell' : 'Start'}</button>
		</div>
		{#if places.repo && own.perKind.length}
			<section aria-label="Repository session">
				<div class={phone.caption}><h3 class={phone.heading}>Or the repository's own session, which drives its goals</h3></div>
				{#each own.perKind as k (k.kind)}
					{@const s = k.session}
					<PhoneRow title={k.label} sub={s && isLive(s) ? stateLabel(s) : s ? `ended${s.endedAt ? ` ${short(Date.now() - Date.parse(s.endedAt))} ago` : ''}` : 'not started'} dot={s && isLive(s) ? (s.state === 'crashing' ? 'warn' : 'ok') : 'muted'}>
						{#snippet right()}
							{#if s && isLive(s)}
								<button type="button" class={phone.btn('default', true)} aria-label="Open the {k.label} session" onclick={() => started(s.id)}>Open</button>
							{:else if s}
								<button type="button" class={phone.btn('default', true)} aria-label="Resume the {k.label} session" disabled={busy} onclick={press(() => own.resume(s.id))}>Resume</button>
							{:else}
								<button type="button" class={phone.btn('default', true)} aria-label="Start with {k.label}" disabled={busy} onclick={press(() => own.start(k.kind))}>Start</button>
							{/if}
						{/snippet}
					</PhoneRow>
				{/each}
				{#if own.picksModel}<PhoneSelect label="pi session's model" bind:value={own.model} options={own.models} />{/if}
			</section>
		{/if}
	{/if}
</PhoneSheet>

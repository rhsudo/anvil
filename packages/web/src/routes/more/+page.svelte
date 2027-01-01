<!-- The phone's More tab: the pages without a tab of their own, the mode, the AI that runs, and whether the Mac answers. -->
<script lang="ts">
	import type { ComponentProps } from 'svelte';
	import { resolve } from '$app/paths';
	import { Icon, PhoneRow, PhoneSheet, phone, press } from '@anvil/design-system';
	import Title from '#lib/Title.svelte';
	import { mode } from '#lib/mode.svelte.ts';
	import RunningAi from '#lib/shell/RunningAi.svelte';
	import { MODES, chooseMode, serverWord } from '#lib/shell/state.svelte.ts';
	import { Mode } from '../../client/anvil/v1/settings_pb.ts';

	let choosing = $state(false);
	/** A mode is being set: the others are off. */
	let switching = $state(false);
	const current = $derived(MODES.find((m) => m.mode === mode.current));
	const answers = $derived(serverWord() === 'ok');
</script>

{#snippet row(props: Omit<ComponentProps<typeof PhoneRow>, 'one' | 'right'>)}
	<PhoneRow one {...props}>
		{#snippet right()}<Icon name="chevron-right" size={22} class="text-muted-foreground" />{/snippet}
	</PhoneRow>
{/snippet}

<Title page="More" />
<div class="h-full overflow-y-auto">
	{@render row({ icon: 'overview', title: 'Overview', sub: 'Where everything stands', href: resolve('/overview') })}
	{@render row({ icon: 'folder', title: 'Local', sub: 'Repositories, branches and worktrees', href: resolve('/local') })}
	{@render row({ icon: 'file', title: 'Files', sub: 'Browse, search and make small edits', href: resolve('/files') })}
	{@render row({ icon: 'settings', title: 'Settings', sub: 'Agents, models and features', href: resolve('/settings') })}
	<div class={phone.caption}><h2 class={phone.heading}>Anvil on your Mac</h2></div>
	{#if current}
		{@render row({ dot: current.mode === Mode.QUIET ? 'muted' : 'ok', title: `${current.name} mode`, sub: current.hint, onclick: () => (choosing = true) })}
	{/if}
	<RunningAi row />
	<PhoneRow one dot={answers ? 'ok' : 'danger'} title={answers ? 'Connected' : `Server ${serverWord()}`} sub={answers ? 'Your Mac answers' : 'Anvil on your Mac needs a look'} />
</div>

<PhoneSheet bind:open={choosing} title="Mode" flush>
	{#each MODES as m (m.mode)}
		<PhoneRow
			one
			title={m.name}
			sub={m.hint}
			disabled={switching}
			onclick={press(async () => {
				switching = true;
				await chooseMode(m.mode).finally(() => (switching = false));
				choosing = false;
			})}
		>
			{#snippet right()}{#if m.mode === mode.current}<Icon name="check" size={22} /><span class="sr-only">now</span>{/if}{/snippet}
		</PhoneRow>
	{/each}
</PhoneSheet>

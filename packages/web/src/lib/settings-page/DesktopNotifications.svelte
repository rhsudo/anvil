<!-- Settings › Notifications on a computer. Its behaviour is notifications.svelte.ts's. -->
<script lang="ts">
	import { btn, CheckboxField, press } from '@anvil/design-system';
	import { KINDS, type Notifications } from './notifications.svelte.ts';

	let { notifications: n }: { notifications: Notifications } = $props();

	const row = 'grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-8 gap-y-2 border-b border-[var(--ds-line)] py-3.5 font-sans';
	const label = 'text-[13px] font-medium text-foreground';
	const small = 'text-[12px] leading-[1.45] text-muted-foreground';
</script>

{#if n.cannot}
	<p class="m-0 py-3.5 font-sans text-[13px] leading-[1.45] text-foreground" data-testid="push-cannot">{n.cannot}</p>
{:else if n.loaded}
	<div class={row}>
		<span class={label} data-testid="push-state">{n.switches ? 'On in this browser' : 'Off in this browser'}</span>
		{#if n.switches}<button type="button" class={btn()} disabled={n.busy} onclick={press(n.turnOff)}>Turn off</button>
		{:else}<button type="button" class={btn('primary')} disabled={n.busy} onclick={press(n.turnOn)}>Turn on</button>{/if}
	</div>
	{#if n.switches}
		{#each KINDS as k (k.kind)}
			<CheckboxField layout="row" label={k.label} help={k.help} checked={n.switches[k.kind]} disabled={n.busy} onchange={(on: boolean) => void n.set(k.kind, on)} />
		{/each}
		<div class={row}>
			<span class={small}>One notification to this browser, to see it arrive.</span>
			<button type="button" class={btn()} disabled={n.busy} onclick={press(n.test)}>Send a test</button>
		</div>
	{/if}
{/if}
{#if n.error}<p role="alert" class="m-0 py-3.5 font-sans text-[12px] text-[var(--ds-danger)]">{n.error}</p>{/if}
{#if n.said}<p role="status" class="m-0 py-3.5 font-sans text-[12px] text-muted-foreground">{n.said}</p>{/if}

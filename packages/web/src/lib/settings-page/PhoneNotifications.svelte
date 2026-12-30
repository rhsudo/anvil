<!-- Settings › Notifications on a phone. Its behaviour is notifications.svelte.ts's. -->
<script lang="ts">
	import { PhoneSwitch, phone, press } from '@anvil/design-system';
	import { KINDS, type Notifications } from './notifications.svelte.ts';

	let { notifications: n }: { notifications: Notifications } = $props();

	const block = 'grid gap-3 border-b border-border px-4 py-3';
</script>

{#if n.cannot}
	<p class="px-4 py-3" data-testid="push-cannot">{n.cannot}</p>
{:else if n.loaded}
	<div class={block}>
		<span class={phone.fieldLabel} data-testid="push-state">{n.switches ? 'On in this browser' : 'Off in this browser'}</span>
		{#if n.switches}<button type="button" class={phone.btn('danger')} disabled={n.busy} onclick={press(n.turnOff)}>Turn off</button>
		{:else}<button type="button" class={phone.btn('primary')} disabled={n.busy} onclick={press(n.turnOn)}>Turn on</button>{/if}
	</div>
	{#if n.switches}
		{#each KINDS as k (k.kind)}
			<PhoneSwitch label={k.label} help={k.help} checked={n.switches[k.kind]} disabled={n.busy} onchange={(on: boolean) => void n.set(k.kind, on)} />
		{/each}
		<div class={block}>
			<span class={phone.fieldHelp}>One notification to this browser, to see it arrive.</span>
			<button type="button" class={phone.btn()} disabled={n.busy} onclick={press(n.test)}>Send a test</button>
		</div>
	{/if}
{/if}
{#if n.error}<p role="alert" class="px-4 py-3 {phone.fieldError}">{n.error}</p>{/if}
{#if n.said}<p role="status" class="px-4 py-3 {phone.fieldHelp}">{n.said}</p>{/if}

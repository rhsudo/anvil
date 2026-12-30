<!-- What switching to Pair or Quiet pauses and stops, asked before it is done. -->
<script lang="ts">
	import { Button, PhoneSheet, press, Sheet, btn, phone } from '@anvil/design-system';
	import { phoneWindow } from '#lib/phone.svelte.ts';
	import { Mode, type ModeItem } from '../../client/anvil/v1/settings_pb.ts';
	import { confirmMode, modeSwitch } from './state.svelte.ts';

	const toPair = $derived(modeSwitch.ask?.target === Mode.PAIR);
	const title = $derived(toPair ? 'Switch to Pair mode?' : 'Go quiet?');
	const yes = $derived(toPair ? 'Switch to Pair' : 'Go quiet');
</script>

{#snippet list(says: string, items: ModeItem[])}
	{#if items.length}
		<div>
			<p class="m-0 mb-1 text-muted-foreground">{says}</p>
			<ul class="m-0 list-disc pl-5">{#each items as item, i (i)}<li>{item.label}</li>{/each}</ul>
		</div>
	{/if}
{/snippet}

{#snippet question()}
	{#if modeSwitch.ask}
		<div class="flex flex-col gap-3 font-sans {phoneWindow() ? '' : 'text-[13px]'}" data-testid="mode-preview">
			{@render list('These sessions pause, and start again when you switch back:', modeSwitch.ask.pause)}
			{@render list('These stop, and what they wrote so far is dropped:', modeSwitch.ask.stop)}
		</div>
	{/if}
{/snippet}

{#if phoneWindow()}
	<PhoneSheet bind:open={modeSwitch.open} {title}>
		{@render question()}
		<div class="{phone.btns} mt-4">
			<button type="button" class={phone.btn()} onclick={() => (modeSwitch.open = false)}>Cancel</button>
			<button type="button" class={phone.btn('primary')} onclick={press(() => confirmMode())}>{yes}</button>
		</div>
	</PhoneSheet>
{:else}
	<Sheet bind:open={modeSwitch.open} {title}>
		{@render question()}
		{#snippet footer()}
			<Button onclick={() => (modeSwitch.open = false)}>Cancel</Button>
			<button type="button" class={btn('primary')} onclick={press(() => confirmMode())}>{yes}</button>
		{/snippet}
	</Sheet>
{/if}

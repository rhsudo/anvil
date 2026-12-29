<script lang="ts">
	// When to snooze a PR until, inside a phone's sheet: the presets, or a date and time.
	import { PhoneRow, phone } from '@anvil/design-system';
	import type { SnoozePreset } from '../client/anvil/v1/queue_pb.ts';

	let { presets, onsnooze }: { presets: SnoozePreset[]; onsnooze: (until: bigint, on: string[]) => void } = $props();

	const id = $props.id();
	let at = $state('');
	const until = $derived(Date.parse(at));
</script>

{#each presets as p (p.id)}<PhoneRow one title={p.label} sub={p.detail} onclick={() => onsnooze(p.until, p.on)} />{/each}
<div class={phone.field(true)}>
	<label for={id} class={phone.fieldLabel}>Until</label>
	<input {id} type="datetime-local" class="{phone.input()} appearance-none" bind:value={at} />
	<button type="button" class={phone.btn('primary')} disabled={!Number.isFinite(until)} onclick={() => onsnooze(BigInt(until), [])}>Snooze</button>
</div>
<p class="px-4 py-2 font-sans text-[14px] text-muted-foreground">Timed snoozes also end on a new review or review request.</p>

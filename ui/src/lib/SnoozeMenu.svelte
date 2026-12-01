<script lang="ts">
	import { queue } from '#lib/api.ts';
	import { act } from '#lib/queue.svelte.ts';
	import type { PullRequest, SnoozePreset } from '../client/anvil/v1/queue_pb.ts';
	import { field, ghost, secondary } from '#lib/ui.ts';

	// The snooze presets for one PR, shared by queue and Overview rows.
	let { member: m, login }: { member: PullRequest; login: string } = $props();

	let presets = $state<SnoozePreset[]>([]);
	let customAt = $state('');
	let menu = $state<HTMLDetailsElement>();

	async function loadPresets() {
		if (presets.length) return;
		const own = m.author.toLowerCase() === login.toLowerCase();
		presets = (await queue.snoozePresets({ own })).presets;
	}

	function snooze(until: bigint, on: string[]) {
		if (menu) menu.open = false;
		act({ url: m.url, field: 'snoozed', value: true }, () => queue.snooze({ urls: [m.url], until, on }));
	}

	function snoozeCustom(event: SubmitEvent) {
		event.preventDefault();
		const at = Date.parse(customAt);
		if (Number.isFinite(at)) snooze(BigInt(at), []);
	}
</script>

<details bind:this={menu} class="relative" ontoggle={() => void loadPresets()}>
	<summary class="{ghost} cursor-pointer list-none">Snooze…</summary>
	<div class="absolute right-0 z-10 mt-1 flex w-64 flex-col gap-1 rounded-lg border bg-popover p-2 text-popover-foreground shadow-md" role="group" aria-label={`Snooze #${m.number}`}>
		{#each presets as p (p.id)}
			<button type="button" class="{ghost} text-left text-foreground" onclick={() => snooze(p.until, p.on)}>{p.label}{p.detail ? ` · ${p.detail}` : ''}</button>
		{/each}
		<form onsubmit={snoozeCustom} class="flex flex-col gap-1 border-t pt-2">
			<label class="text-[length:var(--type-caption)] text-muted-foreground">Until <input type="datetime-local" class={field} bind:value={customAt} /></label>
			<button type="submit" class={secondary} disabled={!customAt}>Snooze</button>
		</form>
		<p class="text-[length:var(--type-caption)] text-muted-foreground">Timed snoozes also end on a new review or review request.</p>
	</div>
</details>

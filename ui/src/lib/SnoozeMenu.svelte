<script lang="ts">
	import { queue } from '#lib/api.ts';
	import { act } from '#lib/queue.svelte.ts';
	import type { PullRequest, SnoozePreset } from '../client/anvil/v1/queue_pb.ts';
	import { btn, input } from '@anvil/design-system';

	// The snooze presets for one PR, shared by queue and Overview rows.
	let { member: m, login }: { member: PullRequest; login: string } = $props();

	let presets = $state<SnoozePreset[]>([]);
	let customAt = $state('');
	let menu = $state<HTMLDetailsElement>();
	let place = $state('');
	// Where the button was when the menu opened: the menu is placed from it.
	let anchor = { top: 0, left: 0 };

	// The menu floats in the viewport on the side of its button with more room, scrolling if it must, so a scrolling
	// grid never clips it.
	function opened() {
		const button = menu?.querySelector('summary');
		if (!menu?.open || !button) return;
		const r = button.getBoundingClientRect();
		anchor = { top: r.top, left: r.left };
		const right = `right:${window.innerWidth - r.right}px`;
		const below = window.innerHeight - r.bottom - 8;
		const above = r.top - 8;
		place =
			below >= 280 || below >= above
				? `top:${r.bottom + 4}px;${right};max-height:${below}px`
				: `bottom:${window.innerHeight - r.top + 4}px;${right};max-height:${above}px`;
		void loadPresets();
	}

	// A scroll or resize that moves the button would leave the menu behind: close it then.
	$effect(() => {
		const moved = () => {
			const r = menu?.open ? menu.querySelector('summary')?.getBoundingClientRect() : undefined;
			if (menu && r && (r.top !== anchor.top || r.left !== anchor.left)) menu.open = false;
		};
		window.addEventListener('scroll', moved, true);
		window.addEventListener('resize', moved);
		return () => {
			window.removeEventListener('scroll', moved, true);
			window.removeEventListener('resize', moved);
		};
	});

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

<details bind:this={menu} ontoggle={opened}>
	<summary class="{btn('ghost')} cursor-pointer list-none">Snooze…</summary>
	<div style={place} class="fixed z-30 flex w-64 overflow-y-auto flex-col gap-1 rounded-lg border bg-popover p-2 text-popover-foreground shadow-md" role="group" aria-label={`Snooze #${m.number}`}>
		{#each presets as p (p.id)}
			<button type="button" class="{btn('ghost')} text-left text-foreground" onclick={() => snooze(p.until, p.on)}>{p.label}{p.detail ? ` · ${p.detail}` : ''}</button>
		{/each}
		<form onsubmit={snoozeCustom} class="flex flex-col gap-1 border-t pt-2">
			<label class="text-[length:var(--type-caption)] text-muted-foreground">Until <input type="datetime-local" class={input} bind:value={customAt} /></label>
			<button type="submit" class={btn()} disabled={!customAt}>Snooze</button>
		</form>
		<p class="text-[length:var(--type-caption)] text-muted-foreground">Timed snoozes also end on a new review or review request.</p>
	</div>
</details>

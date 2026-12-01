<script lang="ts">
	import { queue } from '#lib/api.ts';
	import { act } from '#lib/queue.svelte.ts';
	import type { QueueRow, SnoozePreset } from '../client/anvil/v1/queue_pb.ts';
	import { field, ghost, secondary } from '#lib/ui.ts';

	const tones: Record<string, string> = {
		danger: 'text-destructive',
		warning: 'text-amber-600 dark:text-amber-400',
		success: 'text-emerald-700 dark:text-emerald-400',
		info: 'text-sky-700 dark:text-sky-400',
		muted: 'text-muted-foreground'
	};

	let { row, starred, login }: { row: QueueRow; starred: boolean; login: string } = $props();

	const m = $derived(row.member!);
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

	const checks = $derived(
		row.checks
			? row.checks.total
				? `${row.checks.passed}/${row.checks.total} checks` + (row.checks.failed ? `, ${row.checks.failed} failing` : '')
				: 'No checks'
			: ''
	);
</script>

<li class="flex items-start gap-3 border-b py-3 last:border-b-0" data-testid="queue-row" data-url={m.url}>
	<button
		type="button"
		class="text-lg leading-none {starred ? 'text-amber-500' : 'text-muted-foreground hover:text-foreground'}"
		aria-pressed={starred}
		aria-label={starred ? `Unstar #${m.number}` : `Star #${m.number}`}
		onclick={() =>
			act({ url: m.url, field: 'starred', value: !starred }, () =>
				queue.setStarred({ urls: [m.url], starred: !starred })
			)}>{starred ? '★' : '☆'}</button
	>
	<div class="min-w-0 flex-1">
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a PR on Forgejo, not an app route -->
		<a href={m.url} target="_blank" rel="noreferrer" class="font-medium hover:underline">{m.title}</a>
		<div class="mt-0.5 flex flex-wrap items-center gap-x-1.5 text-[length:var(--type-caption)] text-muted-foreground">
			#{m.number} · {m.repo} · {m.author} · {m.role}
			{#if m.isDraft}· draft{/if}
			· <span title={row.reviewStatus?.details} class={tones[row.reviewStatus?.tone ?? 'muted']}>{row.reviewStatus?.label}</span>
			{#if checks}· {checks}{/if}
			{#if row.conflict === 'conflicts'}· <strong class="text-destructive">Conflicts</strong>{/if}
			{#each m.labels.slice(0, 3) as label (label)}<span class="rounded-full border px-1.5">{label}</span>{/each}
		</div>
		{#if row.backLine}<div class="mt-1 text-[length:var(--type-caption)] text-sky-700 dark:text-sky-400">{row.backLine}</div>{/if}
	</div>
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
	<button
		type="button"
		class={ghost}
		onclick={() => act({ url: m.url, field: 'muted', value: true }, () => queue.setMuted({ urls: [m.url], muted: true }))}
		>Mute</button
	>
</li>

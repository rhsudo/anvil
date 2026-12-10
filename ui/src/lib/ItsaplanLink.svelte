<!--
	A repository's link to an itsaplan project, in its Local header: Link itsaplan offers the projects the key can see,
	the one whose connected repository is this repository's origin first and chosen; the reader confirms. Linked, it
	names the project (opening it) and offers Unlink.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { btn } from '@anvil/design-system';
	import { itsaplan as api } from './api.ts';
	import { reason } from './itsaplan.svelte.ts';
	import type { ItsaplanLink, ItsaplanProject } from '../client/anvil/v1/itsaplan_pb.ts';

	let { path, name, link, onchange }: { path: string; name: string; link: ItsaplanLink | undefined; onchange: () => void } = $props();

	let choosing = $state(false);
	let projects = $state<ItsaplanProject[]>([]);
	let matched = $state(false);
	let chosen = $state('');
	let busy = $state(false);
	let error = $state('');
	const small = 'rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-45';

	async function run(work: () => Promise<unknown>) {
		busy = true;
		error = '';
		try {
			await work();
			return true;
		} catch (e) {
			error = reason(e);
			return false;
		} finally {
			busy = false;
		}
	}
	const open = () =>
		run(async () => {
			const r = await api.suggestLink({ path });
			projects = r.projects;
			matched = r.matched;
			chosen = r.matched ? (r.projects[0]?.ref ?? '') : '';
			choosing = true;
		});
	async function confirm() {
		if (await run(() => api.linkRepository({ path, project: chosen }))) {
			choosing = false;
			onchange();
		}
	}
	async function unlink() {
		if (await run(() => api.unlinkRepository({ path }))) onchange();
	}
</script>

{#if link?.project}
	<a class={small} href="{resolve('/itsaplan/project')}?key={encodeURIComponent(link.project.ref)}" title="Linked to itsaplan's {link.project.name}">itsaplan {link.project.key}</a>
	<button type="button" class={small} disabled={busy} onclick={unlink} aria-label="Unlink {name} from itsaplan">Unlink</button>
{:else if choosing}
	<select class="rounded-[var(--ds-radius)] border border-border bg-card px-1 font-sans text-[12px]" bind:value={chosen} aria-label="itsaplan project for {name}">
		<option value="" disabled>Choose a project…</option>
		{#each projects as p, i (p.id)}
			<option value={p.ref}>{p.key} · {p.name}{i === 0 && matched ? ' (this repository)' : ''}</option>
		{/each}
	</select>
	<button type="button" class={btn('primary')} disabled={busy || !chosen} onclick={confirm}>Link</button>
	<button type="button" class={small} onclick={() => (choosing = false)}>Cancel</button>
{:else}
	<button type="button" class={small} disabled={busy} onclick={open} aria-label="Link {name} to itsaplan">Link itsaplan</button>
{/if}
{#if error}<span role="alert" class="font-sans text-[12px] text-[var(--ds-danger)]">{error}</span>{/if}

<!--
	One itsaplan doc, read-only, rendered from its markdown. Refetched when the project's docs change in itsaplan.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { Banner, Toolbar } from '@anvil/design-system';
	import { fences } from '#lib/diagrams/fences.ts';
	import { itsaplan as api } from '#lib/api.ts';
	import { reason, watchItsaplan } from '#lib/itsaplan.svelte.ts';
	import type { GetDocumentResponse } from '../../../client/anvil/v1/itsaplan_pb.ts';

	const project = $derived(page.url.searchParams.get('project') ?? '');
	// A link whose id isn't a number names nothing (BigInt would throw).
	const raw = $derived(page.url.searchParams.get('id') ?? '');
	const id = $derived(/^\d+$/.test(raw) ? BigInt(raw) : 0n);
	let got = $state<GetDocumentResponse>();
	let projectId = $state(0n);
	let error = $state('');

	async function load(project: string, id: bigint) {
		try {
			got = await api.getDocument({ project, id });
			error = '';
		} catch (e) {
			error = reason(e);
		}
	}
	$effect(() => {
		if (!project || !id) return;
		void load(project, id);
		void api.getProject({ key: project }).then((r) => (projectId = r.project?.id ?? 0n), () => {});
	});
	$effect(() => {
		if (!projectId) return;
		const stop = new AbortController();
		void watchItsaplan([`documents:${projectId}`], () => void load(project, id), stop.signal);
		return () => stop.abort();
	});
</script>

<svelte:head><title>{got?.title ?? 'Doc'} · itsaplan · Anvil</title></svelte:head>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title={got?.title ?? 'Doc'} sub="read-only" />
	<div class="min-h-0 overflow-y-auto">
		{#if error}<Banner tone="danger" icon="alert">{error}</Banner>{/if}
		{#if !id}<Banner tone="danger" icon="alert">This link names no itsaplan doc.</Banner>{/if}
		{#if got}
			<article {@attach fences} class="anvil-markdown px-6 py-4" data-testid="doc">
				<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
				{@html got.html}
			</article>
		{/if}
	</div>
</div>

<!--
	A chat with pi on its own page, until chat docks beside a PR (G9). The chat is in the URL, so a reload (or an Anvil
	restart) reopens it from pi's saved session. Changing the model or thinking level starts a new chat.
-->
<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { ConnectError } from '@connectrpc/connect';
	import { agent, settings } from '#lib/api.ts';
	import ChatView from '#lib/ChatView.svelte';
	import type { Model } from '../../client/anvil/v1/agent_pb.ts';
	import { field, label } from '#lib/ui.ts';

	let models = $state<Model[]>([]);
	let model = $state('');
	let thinking = $state('');
	let chatId = $state('');
	let error = $state('');
	let loading = $state(true);
	const levels = $derived(models.find((m) => m.id === model)?.thinking ?? []);

	/** Opens the chat `id` (empty: a new one) and puts it in the URL. */
	async function open(id: string) {
		error = '';
		try {
			chatId = (await agent.openChat({ chatId: id, model, thinking })).chatId;
			const params = new URLSearchParams({ chat: chatId, model, thinking });
			// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query differs
			await goto(`${resolve('/chat')}?${params}`, { replaceState: true });
		} catch (e) {
			chatId = '';
			error = ConnectError.from(e).rawMessage;
		}
	}

	/** A new model or thinking level: the old chat's process ends (its session stays), a new chat starts. */
	function change() {
		const accepted = models.find((m) => m.id === model)?.thinking ?? [];
		if (!accepted.includes(thinking)) thinking = accepted[0] ?? '';
		if (chatId) void agent.closeChat({ chatId }).catch(() => {});
		chatId = '';
		void open('');
	}

	onMount(() => {
		void (async () => {
			try {
				const [listed, saved] = await Promise.all([agent.listModels({}), settings.getSettings({})]);
				error = listed.unavailable;
				models = listed.models;
				const q = page.url.searchParams;
				const wanted = q.get('model') || saved.settings?.ai?.model;
				model = models.find((m) => m.id === wanted)?.id ?? models[0]?.id ?? '';
				const accepted = models.find((m) => m.id === model)?.thinking ?? [];
				const level = q.get('thinking') || saved.settings?.ai?.thinking || '';
				thinking = accepted.includes(level) ? level : (accepted[0] ?? '');
				if (model) await open(q.get('chat') ?? '');
			} catch (e) {
				error = ConnectError.from(e).rawMessage;
			} finally {
				loading = false;
			}
		})();
	});
</script>

<div class="flex h-[calc(100dvh-7rem)] flex-col gap-4">
	<div class="flex flex-wrap items-end gap-4">
		<h1 class="mr-auto text-xl font-semibold">Chat</h1>
		<label class="flex flex-col gap-1">
			<span class={label}>Model</span>
			<select class={field} bind:value={model} onchange={change} disabled={!models.length}>
				{#each models as m (m.id)}<option value={m.id}>{m.name} · {m.id}</option>{/each}
			</select>
		</label>
		<label class="flex flex-col gap-1">
			<span class={label}>Thinking</span>
			<select class={field} bind:value={thinking} onchange={change} disabled={levels.length < 2}>
				{#each levels as l (l)}<option value={l}>{l}</option>{/each}
			</select>
		</label>
	</div>
	{#if loading}
		<p class="text-muted-foreground" role="status">Starting pi…</p>
	{:else if error}
		<p role="alert" class="text-destructive">{error}</p>
	{/if}
	{#key chatId}
		{#if chatId}<ChatView {chatId} />{/if}
	{/key}
</div>

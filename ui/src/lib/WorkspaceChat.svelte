<!--
	The worktree's chat (G14): one per worktree, kept across restarts. pi is told the review's changes when the chat
	starts (never files that look like secrets); when the review moves on (mode, base or files on disk), "Update chat
	context" sends the changes again as a message, so the conversation carries on.
-->
<script lang="ts">
	import { onMount } from 'svelte';
	import { ConnectError } from '@connectrpc/connect';
	import { agent, settings } from './api.ts';
	import ChatView from './ChatView.svelte';
	import SidePanel from './SidePanel.svelte';
	import { btn } from '@anvil/design-system';
	import type { LocalRef } from './review.svelte.ts';
	import type { ReviewContext } from '../client/anvil/v1/agent_pb.ts';

	let { workspace, fingerprint, onclose }: { workspace: LocalRef; /** The review's state on disk; a change asks again. */ fingerprint: string; onclose: () => void } =
		$props();

	let chatId = $state('');
	let error = $state('');
	/** What pi was told last. */
	let known = $state<ReviewContext>();
	/** The review moved on since. */
	let stale = $state(false);
	let updating = $state(false);

	onMount(() => {
		void (async () => {
			try {
				const [listed, saved] = await Promise.all([agent.listModels({}), settings.getSettings({})]);
				if (listed.unavailable) throw new Error(listed.unavailable);
				const wanted = saved.settings?.ai?.model;
				const model = listed.models.find((m) => m.id === wanted) ?? listed.models[0];
				if (!model) throw new Error('pi has no models.');
				const level = saved.settings?.ai?.thinking ?? '';
				const thinking = model.thinking.includes(level) ? level : (model.thinking[0] ?? '');
				const r = await agent.openChat({ model: model.id, thinking, workspace });
				known = r.context;
				chatId = r.chatId;
			} catch (e) {
				error = e instanceof Error && !(e instanceof ConnectError) ? e.message : ConnectError.from(e).rawMessage;
			}
		})();
	});

	// The mode, the base or the files changed: is what pi knows still the review?
	$effect(() => {
		void [fingerprint, workspace.mode, workspace.base];
		if (!chatId) return;
		let current = true;
		agent
			.getChatContext({ workspace })
			.then((r) => current && (stale = r.chatKey !== r.context?.key))
			.catch(() => {});
		return () => (current = false);
	});

	async function update() {
		updating = true;
		try {
			known = (await agent.updateChatContext({ chatId, workspace })).context;
			stale = false;
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			updating = false;
		}
	}

	const knows = $derived.by(() => {
		const k = known;
		if (!k) return '';
		const parts = [`${k.mode} vs ${k.base}`, `${k.files.length} ${k.files.length === 1 ? 'file' : 'files'}`];
		if (k.leftOut.length) parts.push(`${k.leftOut.map((l) => l.path).join(', ')} left out`);
		if (k.trimmed) parts.push('file list only (too large)');
		return parts.join(' · ');
	});
</script>

<SidePanel title="Chat" {onclose}>
	{#snippet header()}
		{#if knows}
			<p class="text-[length:var(--type-caption)] text-muted-foreground" data-testid="chat-knows" title={known?.leftOut.map((l) => `${l.path}: ${l.reason}`).join('\n')}>
				Knows: {knows}
			</p>
		{/if}
		{#if stale}
			<div class="flex items-center gap-2 text-[length:var(--type-caption)]" role="status">
				<span class="text-[var(--ds-warning)]">The review changed since pi was told.</span>
				<button type="button" class={btn()} disabled={updating} onclick={update}>Update chat context</button>
			</div>
		{/if}
		{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
	{/snippet}
	{#if chatId}
		{#key chatId}<ChatView {chatId} />{/key}
	{:else if !error}
		<p class="text-muted-foreground" role="status">Starting pi…</p>
	{/if}
</SidePanel>

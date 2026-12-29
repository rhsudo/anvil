<!-- Where a local review's comment was, once it is posted to the inbox: who got it, and its thread. For both layouts. -->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { comments } from '#lib/comments.svelte.ts';
	import { sessionName, sessions } from '#lib/terminals.svelte.ts';

	let { link = '' }: { link?: string } = $props();
	const posted = $derived(comments.posted);
	const session = $derived(sessions.list.find((s) => s.id === posted?.sessionId));
</script>

{#if posted}
	<p role="status" class="font-sans text-muted-foreground [overflow-wrap:anywhere]" data-testid="posted">
		Posted to the inbox{posted.sessionId ? ` for ${session ? sessionName(session) : 'the session in this folder'}` : ': no session works in this folder, so none was tagged'}.
		<a class="text-foreground underline {link}" href={resolve(`/inbox?thread=${encodeURIComponent(posted.threadId)}`)}>Open the thread</a>
	</p>
{/if}

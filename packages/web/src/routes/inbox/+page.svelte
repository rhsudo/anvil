<!--
	The inbox (goals/sessions-message-each-other-through-anvi): threads per repository where the reader and Anvil's
	agent sessions write. A thread waits for the reader when an agent wrote last, a question is open or a message is
	held past the agent-to-agent cap. The reader writes, tags running sessions with @, answers questions and lets held
	messages through. Above the threads, the proposals sessions wait on (decided here with the same panels as beside the
	terminal), the manual steps group sessions stopped on (ticked here), and red CI on a goal's PR or main (each failure
	marked touched or a known flake; Rerun when all are flakes). Only what the reader can act on: nothing guessed (an idle session), nothing that only links out of the
	app. Live from the terminals stream.
-->
<script lang="ts">
	import Desktop from '#lib/inbox/Desktop.svelte';
	import Phone from '#lib/inbox/Phone.svelte';
	import { Inbox } from '#lib/inbox/state.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';

	const inbox = new Inbox();
</script>

<!-- A proposal has no phone layout yet (shell/pages.ts): the phone's frame opens this one. -->
{#if phoneWindow() && inbox.kind !== 'proposal'}<Phone {inbox} />{:else}<Desktop {inbox} />{/if}

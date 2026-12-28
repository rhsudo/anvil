<!-- One terminal session (agent terminals): a computer's page and a phone's over one class. -->
<script lang="ts">
	import { page } from '$app/state';
	import { phoneWindow } from '#lib/phone.svelte.ts';
	import Desktop from '#lib/terminal/Desktop.svelte';
	import Phone from '#lib/terminal/Phone.svelte';
	import { SessionPage } from '#lib/terminal/session.svelte.ts';
	import { sessionName } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';

	const session = new SessionPage(() => page.url.searchParams.get('id') ?? '');
</script>

<Title page={session.s ? sessionName(session.s) : 'Terminal'} />
{#if phoneWindow()}<Phone {session} />{:else}<Desktop {session} />{/if}

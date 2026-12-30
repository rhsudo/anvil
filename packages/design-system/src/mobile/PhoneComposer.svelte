<script lang="ts">
	// The message box: a plain text field that grows with its text, and Send. Return starts a new line, as on any phone; with
	// a keyboard attached, Cmd or Ctrl and Return sends. The caller empties `value` once the message is sent, so one that
	// fails is still there.
	import Icon from '../components/Icon.svelte';
	import { press } from '../press.ts';
	import { composer, composerInput, composerSend } from './classes.ts';

	let {
		value = $bindable(''),
		label,
		placeholder = label,
		sending = false,
		disabled = false,
		blocked = false,
		inline = false,
		onsend
	}: {
		value?: string;
		label: string;
		placeholder?: string;
		/** On its way: Send waits, and the text can still be read and edited. */
		sending?: boolean;
		disabled?: boolean;
		/** Send alone waits, for something else on the page. */
		blocked?: boolean;
		/** Inside a page that scrolls, not at the bottom of the screen. */
		inline?: boolean;
		/** Send spins until its promise ends. */
		onsend: (text: string) => void | Promise<unknown>;
	} = $props();

	let box = $state<HTMLTextAreaElement>();
	const ready = $derived(!disabled && !sending && !blocked && value.trim() !== '');

	function grow() {
		if (!box) return;
		// Back to one line first: a text that got shorter needs less. The class caps it, and it scrolls from there.
		box.style.height = '';
		box.style.height = `${box.scrollHeight + box.offsetHeight - box.clientHeight}px`;
	}
	$effect(() => {
		void value;
		grow();
	});

</script>

<!-- A phone turned on its side wraps the text anew. -->
<svelte:window onresize={grow} />

<form
	class={composer(inline)}
	onsubmit={press(async () => ready && (await onsend(value)))}
>
	<textarea
		bind:this={box}
		bind:value
		class={composerInput}
		rows="1"
		{placeholder}
		{disabled}
		aria-label={label}
		onkeydown={(event) => {
			if (event.key !== 'Enter' || !(event.metaKey || event.ctrlKey)) return;
			event.preventDefault();
			box?.form?.querySelector('button')?.click();
		}}
	></textarea>
	<!-- It doesn't take the text's focus, so the phone's keyboard stays up. -->
	<button class={composerSend} aria-label="Send" disabled={!ready} onmousedown={(event) => event.preventDefault()}><Icon name="arrow-up" size={22} /></button>
</form>

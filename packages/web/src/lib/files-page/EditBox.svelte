<!-- The text of a file as it is edited: what is typed is what is saved, so nothing corrects or capitalises it. -->
<script lang="ts">
	import { nameOf } from './words.ts';
	import type { FilesPage } from './state.svelte.ts';

	let { page, wrap, size }: { page: FilesPage; wrap: boolean; size: string } = $props();
</script>

<textarea
	class="block h-full w-full resize-none border-0 bg-[#0a0a0a] px-4 py-3 font-mono leading-[1.5] text-[#fafafa] outline-none {size} {wrap ? 'whitespace-pre-wrap [overflow-wrap:anywhere]' : 'overflow-x-auto whitespace-pre'}"
	aria-label="Text of {nameOf(page.file)}"
	autocapitalize="off"
	autocomplete="off"
	{...{ autocorrect: 'off' }}
	spellcheck="false"
	bind:value={() => page.draft, page.typed}
></textarea>

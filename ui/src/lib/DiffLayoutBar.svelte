<!-- The diff's appearance (quiet changes, unified or split, wrap), shared by Changes and the Guide; saved in the browser. -->
<script lang="ts">
	import { appearance, saveAppearance, type Layout } from './diff.svelte.ts';
	import QuietChip from './QuietChip.svelte';
	import { ghost } from './ui.ts';

	function choose(layout: Layout) {
		appearance.layout = layout;
		saveAppearance();
	}
	function toggleWrap() {
		appearance.wrap = !appearance.wrap;
		saveAppearance();
	}
	const pressed = 'aria-pressed:bg-accent aria-pressed:text-accent-foreground aria-pressed:font-medium';
</script>

<div class="flex items-center gap-1" role="group" aria-label="Layout">
	<QuietChip />
	<button type="button" class="{ghost} {pressed}" aria-pressed={appearance.layout === 'unified'} onclick={() => choose('unified')}>Unified</button>
	<button type="button" class="{ghost} {pressed}" aria-pressed={appearance.layout === 'split'} onclick={() => choose('split')}>Split</button>
	<button type="button" class="{ghost} {pressed}" aria-pressed={appearance.wrap} onclick={toggleWrap}>Wrap</button>
</div>

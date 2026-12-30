<!-- The diff's appearance (quiet changes, unified or split, wrap), shared by Changes and the Guide; saved in the browser. -->
<script lang="ts">
	import { Button, SegmentedControl } from '@anvil/design-system';
	import { appearance, saveAppearance } from './diff.svelte.ts';
	import type { HiddenOf } from './changes/hidden.svelte.ts';
	import QuietChip from './QuietChip.svelte';

	let { of }: { of: HiddenOf } = $props();

	function choose(layout: string) {
		appearance.layout = layout === 'split' ? 'split' : 'unified';
		saveAppearance();
	}
	function toggleWrap() {
		appearance.wrap = !appearance.wrap;
		saveAppearance();
	}
</script>

<div class="flex items-center gap-1.5" role="group" aria-label="Layout">
	<QuietChip {of} />
	<SegmentedControl
		label="Unified or split"
		value={appearance.layout}
		onchange={choose}
		items={[
			{ id: 'unified', label: 'Unified' },
			{ id: 'split', label: 'Split' }
		]}
	/>
	<Button pressed={appearance.wrap} onclick={toggleWrap}>Wrap</Button>
</div>

<script lang="ts">
	// What an optional adapter would add here, and where to set it up (invariant 10): a quiet fact, never an error.
	import { Banner } from '@anvil/design-system';
	import { resolve } from '$app/paths';

	let { text, section, caption = '' }: { text: string; section: string; caption?: string } = $props();
</script>

<Banner tone="info" icon="info">
	<span data-testid="adapter-hint">{text}{#if caption}<span class="text-muted-foreground"> {caption}</span>{/if}</span>
	<a class="ml-auto underline" href="{resolve('/settings')}?section={section}">Set up in Settings</a>
</Banner>

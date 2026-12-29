<!-- Settings. Every setting saves as it is changed. The phone's layout is ANVIL-447's (lib/shell/pages.ts). -->
<script lang="ts">
	import Desktop from '#lib/settings-page/Desktop.svelte';
	import { SettingsPage } from '#lib/settings-page/state.svelte.ts';

	const page = new SettingsPage();
</script>

<Desktop {page} />

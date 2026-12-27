<!-- New issue inside a repository's row (Local): the desktop's form, for that repository. -->
<script lang="ts">
	import Desktop from './new-issue/Desktop.svelte';
	import { NewIssue } from './new-issue/state.svelte.ts';

	let { cwd, onstarted, oncancel }: { cwd: string; onstarted: (id: string) => void; oncancel?: () => void } = $props();

	// svelte-ignore state_referenced_locally
	const form = new NewIssue(cwd, onstarted);
</script>

<Desktop {form} {oncancel} />

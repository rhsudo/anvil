<!-- The AI that runs: its count in the top bar of every phone page, or a row (`row`, on More), and a sheet with each run and its Stop. -->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { Icon, PhoneRow, PhoneSheet, phone, press, toneText } from '@anvil/design-system';
	import { aiRuns, type AiRun } from './state.svelte.ts';

	let { row = false }: { row?: boolean } = $props();

	const runs = $derived(aiRuns());
	const count = $derived(runs.filter((r) => !r.waiting).length);
	let open = $state(false);
	/** The runs asked to stop: each leaves the list when the server says so. */
	let stopping = $state<string[]>([]);
	let error = $state('');

	function show() {
		error = '';
		open = true;
	}

	async function stop(run: AiRun) {
		error = '';
		stopping.push(run.key);
		try {
			await run.stop?.();
		} catch (e) {
			error = `${run.name} wasn't stopped: ${ConnectError.from(e).rawMessage}`;
		} finally {
			stopping = stopping.filter((key) => key !== run.key);
		}
	}
</script>

{#if row}
	<PhoneRow one dot={count ? 'ok' : 'muted'} title={count ? `${count} AI running` : 'No AI is running'} sub="What runs and what waits, each with its Stop" onclick={show}>
		{#snippet right()}<Icon name="chevron-right" size={22} class="text-muted-foreground" />{/snippet}
	</PhoneRow>
{:else if count}
	<button type="button" class={phone.iconBtn} aria-label="{count} AI running" onclick={show}>
		<span class="flex items-center gap-1.5 px-2 text-[14px] font-[550]"><span class="{phone.dot(true)} {toneText('ok')}"></span>{count}</span>
	</button>
{/if}

<PhoneSheet bind:open title="AI running" flush>
	{#if error}<p role="alert" class="m-0 px-4 py-2 {toneText('danger')}">{error}</p>{/if}
	{#each runs as run (run.key)}
		<PhoneRow title={run.name} sub={run.waiting ? 'Waiting its turn' : (run.elapsed ?? 'Running')} dot={run.waiting ? 'muted' : 'ok'}>
			{#snippet right()}
				{#if run.stop}
					<button type="button" class={phone.btn('default', true)} aria-label="Stop {run.name}" disabled={stopping.includes(run.key)} onclick={press(() => stop(run))}>Stop</button>
				{/if}
			{/snippet}
		</PhoneRow>
	{:else}
		<p class="m-0 px-4 py-6 text-center text-muted-foreground">Nothing is running.</p>
	{/each}
</PhoneSheet>

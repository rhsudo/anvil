<!--
	New issue (goals/new-issue): you choose its type and write the problem, then start Claude Code or pi on it. A bug or
	work is drafted from your words, asking only what they leave open; an idea is an interview. The agent works in its
	terminal, using Anvil's own CLI directory with the new-issue skill and Anvil's MCP tools, and proposes the
	issue for your decision. Or Save as written keeps your own title and body as the issue, with no session.
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { issue, terminal } from './api.ts';
	import Editor from './Editor.svelte';
	import { btn, SegmentedControl, TextField } from '@anvil/design-system';
	import { assistant } from './mode.svelte.ts';
	import PiModel from './PiModel.svelte';

	let { cwd, onstarted, oncancel }: { cwd: string; onstarted: (id: string) => void; oncancel?: () => void } = $props();

	// A correction comes from its goal's page: it needs the goal it changes.
	const types = [
		{ id: 'bug', label: 'Bug', title: 'Drafted from your words; asks only what they leave open' },
		{ id: 'work', label: 'Work', title: 'Drafted, then a short scope check' },
		{ id: 'idea', label: 'Idea', title: 'An interview, one question at a time' }
	];
	const placeholders: Record<string, string> = {
		bug: "What's broken: what you did, what happened, what you expected, any evidence.",
		work: 'The change you want, and how to tell it is done.',
		idea: 'The idea, in your words. The agent asks the rest, one question at a time.'
	};
	let issueType = $state('bug');
	// Quiet mode: no agent, so Save as written is the way, and nothing names one.
	const placeholder = $derived(assistant() ? placeholders[issueType] : placeholders[issueType].replace(/ The agent .*$/, ''));
	let problem = $state('');
	// Save as written only: an agent writes its own title.
	let title = $state('');
	let model = $state('');
	let busy = $state(false);
	let error = $state('');

	async function start(kind: 'claude' | 'pi') {
		busy = true;
		error = '';
		try {
			const r = await terminal.startTerminal({ kind, cwd, prompt: problem, purpose: 'issue', issueType, model: kind === 'pi' ? model : '' });
			onstarted(r.session?.id ?? '');
		} catch (err) {
			error = ConnectError.from(err).rawMessage;
		} finally {
			busy = false;
		}
	}
	// Your own title and body, saved as they are: no session, no model.
	async function save() {
		busy = true;
		error = '';
		try {
			const r = await issue.createIssue({ cwd, type: issueType, title, body: problem });
			await goto(resolve(`/local/issue?id=${encodeURIComponent(r.issue?.id ?? '')}`));
		} catch (err) {
			error = ConnectError.from(err).rawMessage;
		} finally {
			busy = false;
		}
	}
</script>

<div class="flex flex-col gap-2" role="form" aria-label="New issue">
	<SegmentedControl items={types} bind:value={issueType} label="Type" />
	<TextField bind:value={title} label="Title" placeholder={assistant() ? 'Only for Save as written: an agent writes its own.' : 'The issue\'s title.'} />
	<Editor bind:value={problem} label="The problem" {placeholder} />
	{#if assistant()}
		<p class="text-[length:var(--type-caption)] text-muted-foreground">
			Runs in {cwd} with Anvil's own setup for the CLI (its issue skill and MCP tools). Nothing is saved or filed until you decide.
		</p>
	{/if}
	{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
	<div class="flex flex-wrap items-center gap-2">
		{#if assistant()}
			<button type="button" class={btn('primary')} disabled={busy || !problem.trim()} onclick={() => start('claude')}>Start with Claude Code</button>
			<button type="button" class={btn()} disabled={busy || !problem.trim()} onclick={() => start('pi')}>Start with pi</button>
			<PiModel bind:value={model} disabled={busy} />
		{/if}
		<button type="button" class={btn(assistant() ? 'default' : 'primary')} disabled={busy || !title.trim() || !problem.trim()} onclick={save}>Save as written</button>
		{#if oncancel}<button type="button" class={btn('ghost')} onclick={oncancel}>Cancel</button>{/if}
	</div>
</div>

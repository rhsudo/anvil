<!--
	What you can do with an approved issue (goals/new-issue): Save keeps it in Anvil's work record; File on Forgejo
	(only when the repository's origin is on the configured Forgejo) saves it and creates it there with Anvil's token.
	A refusal is shown and the issue stays saved, to file again. Its type (bug, idea, correction, work) can be set
	before or after saving (goals/workflow-in-app). Its lane (one of its repository's, Anvil's own; or none) and
	priority are picked here, and New lane… adds one. In a repository linked to an itsaplan project, filing goes there
	instead (File on itsaplan), with that lane (its initiative) and priority; the filed issue's key opens it in Anvil's
	itsaplan pages, and its lane and priority change here (and follow itsaplan).
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { issue as issues } from './api.ts';
	import { itsaplan } from './itsaplan.svelte.ts';
	import { btn, input, SelectField } from '@anvil/design-system';
	import type { Issue, Lane } from '../client/anvil/v1/issue_pb.ts';
	import { PRIORITIES, mayFile } from './board.ts';

	// onchange takes the issue each action returns: the page's copy waits for the push otherwise, and a second pick made
	// before it lands would send the stale lane.
	let { issue, onchange }: { issue: Issue; onchange: (issue: Issue) => void } = $props();

	const types = ['bug', 'idea', 'correction', 'work'].map((t) => ({ value: t, label: t[0].toUpperCase() + t.slice(1) }));

	let busy = $state('');
	let error = $state('');

	// The repository's lanes, read once per folder.
	let lanes = $state<Lane[]>([]);
	$effect(() => {
		const cwd = issue.cwd;
		void issues
			.listLanes({ cwd })
			.then((r) => (lanes = r.lanes))
			.catch(() => (lanes = []));
	});
	const lane = $derived(issue.laneId);
	const priority = $derived(issue.priority);
	// The lane picker: none, the issue's own lane when it is no longer listed (archived), the repository's, then New lane….
	const laneOptions = $derived([
		{ value: '0', label: 'No lane' },
		...(issue.laneId && !lanes.some((l) => l.id === issue.laneId) ? [{ value: String(issue.laneId), label: issue.lane }] : []),
		...lanes.map((l) => ({ value: String(l.id), label: l.name })),
		{ value: 'new', label: 'New lane…' }
	]);
	const priorityOptions = [{ value: '', label: 'No priority' }, ...PRIORITIES.map((p) => ({ value: p, label: p[0].toUpperCase() + p.slice(1) }))];
	function setLane(to: bigint, p: string) {
		void act('Setting', () => issues.setIssueLane({ id: issue.id, laneId: to, priority: p }));
	}
	// New lane…: named inline, made, then the issue put in it.
	let naming = $state(false);
	let name = $state('');
	function addLane() {
		const n = name.trim();
		if (!n) return;
		void act('Setting', async () => {
			const made = await issues.createLane({ cwd: issue.cwd, name: n });
			lanes = [...lanes, ...(made.lane ? [made.lane] : [])];
			naming = false;
			name = '';
			return issues.setIssueLane({ id: issue.id, laneId: made.lane?.id ?? 0n, priority });
		});
	}

	async function act(what: 'Saving' | 'Filing' | 'Typing' | 'Setting', call: () => Promise<{ issue?: Issue }>) {
		busy = what;
		error = '';
		try {
			const r = await call();
			if (r.issue) onchange(r.issue);
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
			// A failed filing still saved it: show what is stored now.
			const now = await issues.getIssue({ id: issue.id }).catch(() => undefined);
			if (now?.issue) onchange(now.issue);
		} finally {
			busy = '';
		}
	}
	const row = 'grid min-h-8 grid-cols-[76px_minmax(0,1fr)] items-center gap-x-3';
	const label = 'text-[13px] text-muted-foreground';
</script>

<!-- Labelled rows (Type, Forgejo), aligned with the issue page's State and Goal rows. -->
<div class="flex flex-col gap-2.5" role="group" aria-label="Issue actions">
	<div class={row}>
		<span class={label}>Type</span>
		<SelectField ariaLabel="Type" quiet value={issue.type} options={types} onchange={(t: string) => act('Typing', () => issues.setIssueType({ id: issue.id, type: t }))} />
	</div>
	<div class={row}>
		<span class={label}>{issue.itsaplanKey || issue.itsaplanProject ? 'itsaplan' : 'Forgejo'}</span>
		{#if issue.itsaplanKey}
			<p class="m-0 min-w-0 truncate text-[length:var(--type-control)]" data-testid="itsaplan-key">
				<a class="font-mono text-[13px] hover:underline" href="{resolve('/itsaplan/issue')}?id={issue.itsaplanId}">{issue.itsaplanKey}</a>
			</p>
		{:else if issue.progress === 'filed'}
			<p class="m-0 min-w-0 truncate text-[length:var(--type-control)]">
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- Forgejo's page, outside Anvil -->
				Filed: <a class="underline" href={issue.forgejoUrl} target="_blank" rel="noreferrer">{issue.forgejoUrl}</a>
			</p>
		{:else}
			<div class="flex flex-wrap items-center gap-2">
				<span class="text-[length:var(--type-control)] text-muted-foreground" data-testid="issue-progress"
					>{issue.progress === 'saved' ? 'Saved in Anvil, not filed.' : `Approved. Save it, or file it on ${issue.itsaplanProject ? 'itsaplan' : 'Forgejo'}.`}</span
				>
				{#if issue.progress === 'approved'}
					<button type="button" class={btn('primary')} disabled={!!busy} onclick={() => act('Saving', () => issues.saveIssue({ id: issue.id }))}>Save</button>
				{/if}
				{#if issue.itsaplanProject && !mayFile(itsaplan.status)}
					<span class="text-[length:var(--type-caption)] text-muted-foreground">Sign in to itsaplan to file it.</span>
				{:else if issue.itsaplanProject}
					<button type="button" class={btn()} disabled={!!busy} onclick={() => act('Filing', () => issues.fileIssue({ id: issue.id }))}
						>File on itsaplan</button
					>
				{:else if issue.forgejoRepo}
					<button type="button" class={btn()} disabled={!!busy} onclick={() => act('Filing', () => issues.fileIssue({ id: issue.id }))}>File on Forgejo</button>
				{:else}
					<span class="text-[length:var(--type-caption)] text-muted-foreground">Its origin is not on the configured Forgejo, so it can only be saved.</span>
				{/if}
				{#if busy}<span class="text-[length:var(--type-caption)] text-muted-foreground" role="status">{busy}…</span>{/if}
			</div>
		{/if}
	</div>
	<!-- The lane and priority, a row each: Anvil's own; on a filed itsaplan issue, set on itsaplan too. -->
	<div class="contents" data-testid="issue-lane">
		<div class={row}>
			<span class={label}>Lane</span>
			<div class="flex min-w-0 flex-col gap-2">
				<SelectField
					ariaLabel="Lane"
					quiet
					value={naming ? 'new' : String(lane)}
					disabled={!!busy}
					options={laneOptions}
					onchange={(v: string) => {
						if (v === 'new') naming = true;
						else setLane(BigInt(v), priority);
					}}
				/>
				{#if naming}
					<form
						class="flex items-center gap-2"
						onsubmit={(e) => {
							e.preventDefault();
							addLane();
						}}
					>
						<input class="{input} w-40" aria-label="New lane" placeholder="Lane name" bind:value={name} />
						<button type="submit" class={btn()} disabled={!!busy || !name.trim()}>Add</button>
						<button type="button" class={btn('ghost')} onclick={() => (naming = false)}>Cancel</button>
					</form>
				{/if}
			</div>
		</div>
		<div class={row}>
			<span class={label}>Priority</span>
			<div class="flex min-w-0 items-center gap-2">
				<div class="min-w-0 flex-1"><SelectField ariaLabel="Priority" quiet value={priority} disabled={!!busy} options={priorityOptions} onchange={(v: string) => setLane(lane, v)} /></div>
				{#if busy === 'Setting'}<span class="text-[12px] text-muted-foreground" role="status">Setting…</span>{/if}
			</div>
		</div>
	</div>
	{#if error}<p role="alert" class="m-0 pl-[88px] text-[var(--ds-danger)]">{error}</p>{/if}
</div>

<!--
	What you can do with an approved issue (goals/new-issue): Save keeps it in Anvil's work record. Its type (bug, idea,
	correction, work) can be set before or after saving (goals/workflow-in-app). Its lane (one of its repository's; or
	none), priority and milestone are picked here, and New lane… adds one. An issue filed on Forgejo before Anvil stopped filing
	links there.
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { issue as issues } from './api.ts';
	import { btn, input, SelectField } from '@anvil/design-system';
	import type { Issue, Lane, Milestone } from '../client/anvil/v1/issue_pb.ts';
	import { NO_MILESTONE, PRIORITIES } from './board.ts';

	// onchange takes the issue each action returns: the page's copy waits for the push otherwise, and a second pick made
	// before it lands would send the stale lane.
	let { issue, onchange }: { issue: Issue; onchange: (issue: Issue) => void } = $props();

	const types = ['bug', 'idea', 'correction', 'work'].map((t) => ({ value: t, label: t[0].toUpperCase() + t.slice(1) }));

	let busy = $state('');
	/** Saved from here: said once in place of the button. */
	let saved = $state(false);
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
	let milestones = $state<Milestone[]>([]);
	$effect(() => {
		void issues.listMilestones({}).then(
			(r) => (milestones = r.milestones),
			() => {}
		);
	});
	// The issue's own first when the list hasn't come: the picker never shows it as none.
	const milestoneOptions = $derived([
		{ value: '0', label: NO_MILESTONE },
		...(issue.milestoneId && !milestones.some((m) => m.id === issue.milestoneId) ? [{ value: String(issue.milestoneId), label: issue.milestone }] : []),
		...milestones.map((m) => ({ value: String(m.id), label: m.name }))
	]);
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

	async function act(what: 'Saving' | 'Typing' | 'Setting', call: () => Promise<{ issue?: Issue }>) {
		busy = what;
		error = '';
		try {
			const r = await call();
			if (r.issue) onchange(r.issue);
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
			// What a refused action left: show what is stored now.
			const now = await issues.getIssue({ id: issue.id }).catch(() => undefined);
			if (now?.issue) onchange(now.issue);
		} finally {
			busy = '';
		}
	}
	async function save() {
		await act('Saving', () => issues.saveIssue({ id: issue.id }));
		saved = !error;
	}
	const row = 'grid min-h-8 grid-cols-[76px_minmax(0,1fr)] items-center gap-x-3';
	const label = 'text-[13px] text-muted-foreground';
</script>

<!-- Labelled rows (Type, Lane), aligned with the issue page's State and Goal rows. -->
<div class="flex flex-col gap-2.5" role="group" aria-label="Issue actions">
	<div class={row}>
		<span class={label}>Type</span>
		<SelectField ariaLabel="Type" quiet value={issue.type} options={types} onchange={(t: string) => act('Typing', () => issues.setIssueType({ id: issue.id, type: t }))} />
	</div>
	{#if issue.progress === 'approved' || saved}
		<div class={row}>
			<span class={label}>Record</span>
			<div class="flex flex-wrap items-center gap-2">
				<span class="text-[length:var(--type-control)] text-muted-foreground" data-testid="issue-progress">{issue.progress === 'approved' ? 'Approved, not saved yet.' : 'Saved in Anvil.'}</span>
				{#if issue.progress === 'approved'}<button type="button" class={btn('primary')} disabled={!!busy} onclick={save}>Save</button>{/if}
				{#if busy}<span class="text-[length:var(--type-caption)] text-muted-foreground" role="status">{busy}…</span>{/if}
			</div>
		</div>
	{/if}
	{#if issue.forgejoUrl}
		<div class={row}>
			<span class={label}>Forgejo</span>
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- Forgejo's page, outside Anvil -->
			<a class="min-w-0 truncate text-[length:var(--type-control)] underline" href={issue.forgejoUrl} target="_blank" rel="noreferrer">{issue.forgejoUrl}</a>
		</div>
	{/if}
	<!-- The lane and priority, a row each. -->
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
	<div class={row}>
		<span class={label}>Milestone</span>
		<SelectField
			ariaLabel="Milestone"
			quiet
			value={String(issue.milestoneId)}
			disabled={!!busy}
			options={milestoneOptions}
			onchange={(v: string) => act('Setting', () => issues.setIssueMilestone({ id: issue.id, milestoneId: BigInt(v) }))}
		/>
	</div>
	{#if error}<p role="alert" class="m-0 pl-[88px] text-[var(--ds-danger)]">{error}</p>{/if}
</div>

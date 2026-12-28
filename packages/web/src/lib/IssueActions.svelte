<!--
	What you can do with an approved issue (goals/new-issue): Save keeps it in Anvil's work record. Its type (bug, idea,
	correction, work) can be set before or after saving (goals/workflow-in-app). Its lane (one of its repository's; or
	none), priority and milestone are picked here, and New lane… adds one. An issue filed on Forgejo before Anvil stopped filing
	links there. Its behaviour is issue-page/properties.svelte.ts's.
-->
<script lang="ts">
	import { btn, input, SelectField } from '@anvil/design-system';
	import type { Issue } from '../client/anvil/v1/issue_pb.ts';
	import { IssueProperties, PRIORITY_CHOICES, TYPES } from './issue-page/properties.svelte.ts';

	let { issue, onchange }: { issue: Issue; onchange: (issue: Issue) => void } = $props();

	const form = new IssueProperties(
		() => issue,
		(i) => onchange(i)
	);
	const row = 'grid min-h-8 grid-cols-[76px_minmax(0,1fr)] items-center gap-x-3';
	const label = 'text-[13px] text-muted-foreground';
</script>

<!-- Labelled rows (Type, Lane), aligned with the issue page's State and Goal rows. -->
<div class="flex flex-col gap-2.5" role="group" aria-label="Issue actions">
	<div class={row}>
		<span class={label}>Type</span>
		<SelectField ariaLabel="Type" quiet value={issue.type} options={TYPES} onchange={form.setType} />
	</div>
	{#if issue.progress === 'approved' || form.saved}
		<div class={row}>
			<span class={label}>Record</span>
			<div class="flex flex-wrap items-center gap-2">
				<span class="text-[length:var(--type-control)] text-muted-foreground" data-testid="issue-progress">{issue.progress === 'approved' ? 'Approved, not saved yet.' : 'Saved in Anvil.'}</span>
				{#if issue.progress === 'approved'}<button type="button" class={btn('primary')} disabled={!!form.busy} onclick={form.save}>Save</button>{/if}
				{#if form.busy}<span class="text-[length:var(--type-caption)] text-muted-foreground" role="status">{form.busy}…</span>{/if}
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
					value={form.naming ? 'new' : String(issue.laneId)}
					disabled={!!form.busy}
					options={[...form.lanes, { value: 'new', label: 'New lane…' }]}
					onchange={(v: string) => {
						if (v === 'new') form.naming = true;
						else void form.setLane(v);
					}}
				/>
				{#if form.naming}
					<form
						class="flex items-center gap-2"
						onsubmit={(e) => {
							e.preventDefault();
							void form.addLane();
						}}
					>
						<input class="{input} w-40" aria-label="New lane" placeholder="Lane name" bind:value={form.name} />
						<button type="submit" class={btn()} disabled={!!form.busy || !form.name.trim()}>Add</button>
						<button type="button" class={btn('ghost')} onclick={() => (form.naming = false)}>Cancel</button>
					</form>
				{/if}
			</div>
		</div>
		<div class={row}>
			<span class={label}>Priority</span>
			<div class="flex min-w-0 items-center gap-2">
				<div class="min-w-0 flex-1"><SelectField ariaLabel="Priority" quiet value={issue.priority} disabled={!!form.busy} options={PRIORITY_CHOICES} onchange={form.setPriority} /></div>
				{#if form.busy === 'Setting'}<span class="text-[12px] text-muted-foreground" role="status">Setting…</span>{/if}
			</div>
		</div>
	</div>
	<div class={row}>
		<span class={label}>Milestone</span>
		<SelectField
			ariaLabel="Milestone"
			quiet
			value={String(issue.milestoneId)}
			disabled={!!form.busy}
			options={form.milestones}
			onchange={form.setMilestone}
		/>
	</div>
	{#if form.error}<p role="alert" class="m-0 pl-[88px] text-[var(--ds-danger)]">{form.error}</p>{/if}
</div>

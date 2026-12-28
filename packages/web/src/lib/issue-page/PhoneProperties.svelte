<!-- An issue's type, lane, priority and milestone on a phone, each changed in a sheet. Its behaviour is properties.svelte.ts's. -->
<script lang="ts">
	import { Icon, PhoneRow, PhoneSheet, PhoneTextField, phone } from '@anvil/design-system';
	import type { Issue } from '../../client/anvil/v1/issue_pb.ts';
	import { IssueProperties, PRIORITY_CHOICES, TYPES } from './properties.svelte.ts';

	let { issue, onchange }: { issue: Issue; onchange: (issue: Issue) => void } = $props();

	const form = new IssueProperties(
		() => issue,
		(i) => onchange(i)
	);

	const PROPERTIES = $derived([
		{ label: 'Type', value: issue.type, choices: TYPES, set: form.setType },
		{ label: 'Lane', value: String(issue.laneId), choices: form.lanes, set: form.setLane },
		{ label: 'Priority', value: issue.priority, choices: PRIORITY_CHOICES, set: form.setPriority },
		{ label: 'Milestone', value: String(issue.milestoneId), choices: form.milestones, set: form.setMilestone }
	]);
	/** The one whose sheet is open. */
	let picking = $state('');
	const picked = $derived(PROPERTIES.find((p) => p.label === picking));
	const said = (p: (typeof PROPERTIES)[number]) => p.choices.find((c) => c.value === p.value)?.label ?? p.value;

	function open(label: string) {
		form.error = '';
		picking = label;
	}
	/** The sheet closes once Anvil took the change; a refusal shows in it. */
	async function set(change: Promise<boolean>) {
		if (await change) picking = '';
	}
</script>

{#snippet refused()}
	{#if form.error}<p role="alert" class="px-4 py-2 text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{form.error}</p>{/if}
{/snippet}

{#if issue.progress === 'approved' || form.saved}
	<div class="flex items-center gap-3 px-4 pb-3">
		<p class="flex-1 text-[14px] text-muted-foreground" data-testid="issue-progress">{issue.progress === 'approved' ? 'Approved, not saved yet.' : 'Saved in Anvil.'}</p>
		{#if issue.progress === 'approved'}<button type="button" class={phone.btn('primary', true)} disabled={!!form.busy} onclick={form.save}>Save</button>{/if}
	</div>
{/if}
{#if !picked}{@render refused()}{/if}
<div class={phone.fields}>
	{#each PROPERTIES as p (p.label)}
		<PhoneRow title={p.label} sub={said(p)} onclick={() => open(p.label)}>
			{#snippet right()}<Icon name="chevron-right" size={18} class="mt-1 text-muted-foreground" />{/snippet}
		</PhoneRow>
	{/each}
</div>

<PhoneSheet title={picked?.label ?? ''} flush bind:open={() => !!picked, (on: boolean) => void (on || (picking = ''))}>
	{#if picked}
		{@render refused()}
		<div class={phone.fields} role="radiogroup" aria-label={picked.label}>
			{#each picked.choices as c (c.value)}
				<button type="button" role="radio" aria-checked={c.value === picked.value} class="{phone.row(true)} disabled:opacity-45" disabled={!!form.busy} onclick={() => (c.value === picked.value ? (picking = '') : void set(picked.set(c.value)))}>
					<span class="{phone.rowText} {phone.rowTitle}">{c.label}</span>
					{#if c.value === picked.value}<Icon name="check" size={20} />{/if}
				</button>
			{/each}
		</div>
		{#if picked.label === 'Lane'}
			<form
				onsubmit={(e) => {
					e.preventDefault();
					void set(form.addLane());
				}}
			>
				<PhoneTextField label="New lane" autocomplete="off" bind:value={form.name} />
				<div class="px-4 pt-3"><button type="submit" class="{phone.btn()} w-full" disabled={!!form.busy || !form.name.trim()}>Add lane</button></div>
			</form>
		{/if}
	{/if}
</PhoneSheet>

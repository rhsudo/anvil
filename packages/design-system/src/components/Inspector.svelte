<script lang="ts">
	// A PR's right-hand inspector: readiness, the actions with why not, people, labels and milestone, and the commit
	// metadata. It draws; the caller holds the state: which action runs, which picker is open, what it shows.
	import { btn, inspHeading, inspLabel, inspSection, kv, kvKey, kvValue, pill, stackList, stackRow, toneText } from '../classes.ts';
	import { press } from '../press.ts';
	import ProgressBar from './ProgressBar.svelte';
	import Tag from './Tag.svelte';
	import type { InspectorAction, InspectorField, InspectorLabel, InspectorPerson, ReviewState, Tone } from '../types.ts';
	import type { Snippet } from 'svelte';

	let {
		status = '',
		readiness,
		checks,
		actions = [],
		busy = '',
		reviewers = [],
		assignees = [],
		labels = [],
		milestone = '',
		editing = '',
		editBlocked = {},
		unsupported = [],
		head = '',
		base = '',
		updated = '',
		unread = '',
		onEdit,
		onAction,
		confirming = false,
		notice,
		confirm,
		picker,
		meta
	}: {
		/** Shown alone while there is nothing else to show: loading, or why it could not load. */
		status?: string;
		readiness?: ReviewState;
		/** The checks bar under readiness; left out when unknown. */
		checks?: { passed: number; total: number };
		actions?: InspectorAction[];
		/** The action running now: every action waits. */
		busy?: string;
		reviewers?: InspectorPerson[];
		assignees?: string[];
		labels?: InspectorLabel[];
		milestone?: string;
		/** The field whose picker is open. */
		editing?: InspectorField | '';
		/** Why a field cannot be edited now; its Edit is disabled with that reason. */
		editBlocked?: Partial<Record<InspectorField, string>>;
		/** What this PR's forge doesn't have, by name: such a field is left out, but reviewers stay, without Edit. */
		unsupported?: string[];
		head?: string;
		base?: string;
		updated?: string;
		unread?: string;
		onEdit?: (field: InspectorField) => void;
		onAction?: (action: InspectorAction) => Promise<unknown>;
		/** Under readiness: a note, an error. */
		notice?: Snippet;
		/** An action asks for confirmation: `confirm` shows in place of the actions. */
		confirming?: boolean;
		/** The confirmation (a comment and a button, say). */
		confirm?: Snippet;
		/** The open field's picker, under its section. */
		picker?: Snippet<[InspectorField]>;
		/** Extra rows under Meta. */
		meta?: Snippet;
	} = $props();

	const verdict: Record<InspectorPerson['verdict'], { mark: string; tone: Tone; label: string }> = {
		approved: { mark: '✓', tone: 'ok', label: 'Approved' },
		'changes-requested': { mark: '✕', tone: 'danger', label: 'Changes requested' },
		commented: { mark: '●', tone: 'draft', label: 'Commented' },
		dismissed: { mark: '–', tone: 'draft', label: 'Dismissed' },
		pending: { mark: '○', tone: 'warn', label: 'Review pending' }
	};

	const checksPct = $derived(checks?.total ? Math.round((checks.passed / checks.total) * 100) : 100);
	const small = 'font-sans text-[12px]';
</script>

{#snippet heading(field: InspectorField, title: string)}
	{@const why = editBlocked[field]}
	<div class="mb-2 flex items-center">
		<h3 class="{inspLabel} m-0">{title}</h3>
		{#if !unsupported.includes(field)}<button
			type="button"
			class="ml-auto {small} text-muted-foreground hover:text-foreground disabled:text-[var(--ds-meta)]"
			disabled={!!why}
			title={why}
			aria-expanded={editing === field}
			onclick={() => onEdit?.(field)}>Edit</button
		>{/if}
	</div>
{/snippet}

{#snippet pick(field: InspectorField)}
	{#if editing === field && picker}<div class="mt-2">{@render picker(field)}</div>{/if}
{/snippet}

<aside class="min-h-0 overflow-y-auto border-l border-border bg-[var(--ds-panel)]" aria-label="Pull request details" data-testid="pr-sidebar">
	{#if status || !readiness}
		<p class="{inspSection} m-0 {small} text-muted-foreground">{status}</p>
	{:else}
		<div class={inspSection}>
			<h3 class={inspHeading}>Ready to merge?</h3>
			<p class="m-0 mb-1.5 font-sans text-[13px] font-semibold {toneText(readiness.tone)}" data-testid="readiness">{readiness.label}</p>
			{#if readiness.details?.length}
				<ul class="m-0 list-disc pl-4 {small} leading-[1.5] text-muted-foreground">
					{#each readiness.details as detail (detail)}<li>{detail}</li>{/each}
				</ul>
			{/if}
			{#if checks}
				<div class="mt-2 flex items-center gap-2">
					<span class="whitespace-nowrap font-mono text-[12px] text-muted-foreground">{checks.total ? `${checks.passed}/${checks.total} checks` : 'no checks'}</span>
					<ProgressBar value={checksPct} label="Checks passed" />
				</div>
			{/if}
			{#if notice}<div class="mt-2 flex flex-col gap-1 {small}">{@render notice()}</div>{/if}
		</div>

		{#if actions.length || confirming}<div class={inspSection}>
			<h3 class={inspHeading}>Actions</h3>
			{#if confirming && confirm}
				{@render confirm()}
			{:else}
				<div class="flex flex-col gap-1.5">
					{#each actions as action (action.id)}
						<!-- An action that can't run now says why, in text after it: its name stays its label. -->
						<button
							type="button"
							class="{btn(action.primary ? 'primary' : 'default')} w-full justify-center"
							disabled={!!action.why || !!busy}
							title={action.why}
							onclick={press(async () => onAction?.(action))}>{action.label}</button
						>
						{#if action.why}<p class="m-0 -mt-0.5 {small} text-muted-foreground">{action.why}</p>{/if}
					{/each}
				</div>
			{/if}
		</div>{/if}

		<div class={inspSection} data-testid="reviewers">
			{@render heading('reviewers', 'Reviewers')}
			<div class={stackList}>
				{#each reviewers as person (person.login)}
					{@const v = verdict[person.verdict]}
					<div class={stackRow}>
						<span class={pill(v.tone)} title={v.label} aria-label={v.label}>{v.mark}</span>
						<span class="font-mono">{person.login}</span>
					</div>
				{:else}
					<div class="{small} text-muted-foreground">None yet</div>
				{/each}
			</div>
			{@render pick('reviewers')}
		</div>

		{#if !unsupported.includes('assignees')}<div class={inspSection} data-testid="assignees">
			{@render heading('assignees', 'Assignees')}
			<div class={stackList}>
				{#each assignees as login (login)}<div class="{stackRow} font-mono">{login}</div>{:else}<div class="{small} text-muted-foreground">No one</div>{/each}
			</div>
			{@render pick('assignees')}
		</div>{/if}

		{#if !unsupported.includes('labels')}<div class={inspSection} data-testid="labels">
			{@render heading('labels', 'Labels')}
			<div class="flex flex-wrap gap-1">
				{#each labels as label (label.name)}<Tag dot={label.color ? `#${label.color}` : 'var(--color-info)'}>{label.name}</Tag>{:else}<span
						class="{small} text-muted-foreground">None</span
					>{/each}
			</div>
			{@render pick('labels')}
		</div>{/if}

		{#if !unsupported.includes('milestone')}<div class={inspSection} data-testid="milestone">
			{@render heading('milestone', 'Milestone')}
			<div class="{small} {milestone ? 'text-foreground/85' : 'text-muted-foreground'}">{milestone || 'None'}</div>
			{@render pick('milestone')}
		</div>{/if}

		{#if head || base || updated || unread || meta}
			<div class={inspSection}>
				<h3 class={inspHeading}>Meta</h3>
				{#if head}<div class={kv}><span class={kvKey}>head</span><span class={kvValue}>{head}</span></div>{/if}
				{#if base}<div class={kv}><span class={kvKey}>base</span><span class={kvValue}>{base}</span></div>{/if}
				{#if updated}<div class={kv}><span class={kvKey}>updated</span><span class={kvValue}>{updated}</span></div>{/if}
				{#if unread}<div class={kv}><span class={kvKey}>unread</span><span class={kvValue}>{unread}</span></div>{/if}
				{#if meta}{@render meta()}{/if}
			</div>
		{/if}
	{/if}
</aside>

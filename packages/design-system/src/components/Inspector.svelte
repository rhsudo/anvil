<script lang="ts">
	// A PR's right-hand inspector: readiness, the actions with why not, people, labels, and the commit metadata.
	import { inspHeading, inspSection, kv, kvKey, kvValue, menuWhy, pill, stackList, stackRow, toneText } from '../classes.ts';
	import ProgressBar from './ProgressBar.svelte';
	import Tag from './Tag.svelte';
	import type { PullRequestData, ReviewState, Tone } from '../types.ts';
	import type { Snippet } from 'svelte';

	export interface InspectorAction {
		label: string;
		why?: string;
		onselect?: () => void;
	}

	export interface InspectorPerson {
		login: string;
		verdict: 'approved' | 'changes-requested' | 'commented' | 'dismissed' | 'pending';
	}

	let {
		pr,
		readiness,
		actions,
		reviewers = [],
		assignees = [],
		labels = [],
		milestone = '',
		onEdit,
		onAction,
		meta
	}: {
		pr: PullRequestData;
		readiness: ReviewState;
		actions: InspectorAction[];
		reviewers?: InspectorPerson[];
		assignees?: string[];
		labels?: string[];
		milestone?: string;
		/** Opens the picker for a field: reviewers, assignees, labels or milestone. */
		onEdit?: (field: 'reviewers' | 'assignees' | 'labels' | 'milestone') => void;
		onAction?: (action: InspectorAction) => void;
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

	const checksPct = $derived(pr.checks?.total ? Math.round((pr.checks.passed / pr.checks.total) * 100) : 100);
	const checkText = $derived(pr.checks?.total ? `${pr.checks.passed}/${pr.checks.total} checks` : 'no checks');
</script>

<aside class="min-h-0 overflow-y-auto border-l border-border bg-[var(--ds-panel)]" aria-label="Pull request details">
	<div class={inspSection}>
		<h3 class={inspHeading}>Ready to merge?</h3>
		<p class="m-0 mb-1.5 font-sans text-[13px] font-semibold {toneText(readiness.tone)}">{readiness.label}</p>
		{#if readiness.details?.length}
			<ul class="m-0 list-disc pl-4 font-sans text-[12px] leading-[1.5] text-muted-foreground">
				{#each readiness.details as detail (detail)}<li>{detail}</li>{/each}
			</ul>
		{/if}
		<div class="mt-2 flex items-center gap-2">
			<span class="whitespace-nowrap font-mono text-[12px] text-muted-foreground">{checkText}</span>
			<ProgressBar value={checksPct} label="Checks passed" />
		</div>
	</div>

	<div class={inspSection}>
		<h3 class={inspHeading}>Actions</h3>
		<div class={stackList}>
			{#each actions as action (action.label)}
				<!-- An action that can't run now says why, in text: disabled, so it is announced as unavailable. -->
				<button
					type="button"
					class="inline-flex h-6 items-center justify-start gap-1 rounded-[var(--ds-radius)] px-1 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground disabled:text-[var(--ds-meta)] disabled:hover:bg-transparent"
					disabled={!!action.why}
					onclick={() => onAction?.(action)}
					>{action.label}{#if action.why}<span class={menuWhy}>{action.why}</span>{/if}</button
				>
			{/each}
		</div>
	</div>

	{#snippet editButton(field: 'reviewers' | 'assignees' | 'labels' | 'milestone')}
		<button
			type="button"
			class="ml-auto font-sans text-[12px] text-muted-foreground hover:text-foreground"
			aria-haspopup="dialog"
			onclick={() => onEdit?.(field)}>Edit</button
		>
	{/snippet}

	<div class={inspSection}>
		<h3 class={inspHeading}>Reviewers {@render editButton('reviewers')}</h3>
		<div class={stackList}>
			{#if !reviewers.length}
				<div class="font-sans text-[12px] text-muted-foreground">None yet</div>
			{/if}
			{#each reviewers as person (person.login)}
				{@const v = verdict[person.verdict]}
				<div class={stackRow}>
					<span class={pill(v.tone)} title={v.label} aria-label={v.label}>{v.mark}</span>
					<span class="font-mono">{person.login}</span>
				</div>
			{/each}
		</div>
	</div>

	<div class={inspSection}>
		<h3 class={inspHeading}>Assignees {@render editButton('assignees')}</h3>
		<div class="font-sans text-[12px] text-muted-foreground">{assignees.length ? assignees.join(', ') : 'No one'}</div>
	</div>

	<div class={inspSection}>
		<h3 class={inspHeading}>Labels {@render editButton('labels')}</h3>
		<div class="flex flex-wrap gap-1">
			{#if !labels.length}<span class="font-sans text-[12px] text-muted-foreground">None</span>{/if}
			{#each labels as name (name)}<Tag dot="var(--color-info)">{name}</Tag>{/each}
		</div>
	</div>

	<div class={inspSection}>
		<h3 class={inspHeading}>Milestone {@render editButton('milestone')}</h3>
		<div class="font-sans text-[12px] text-muted-foreground">{milestone || 'None'}</div>
	</div>

	<div class={inspSection}>
		<h3 class={inspHeading}>Meta</h3>
		{#if pr.head}<div class={kv}><span class={kvKey}>head</span><span class={kvValue}>{pr.head}</span></div>{/if}
		{#if pr.base}<div class={kv}><span class={kvKey}>base</span><span class={kvValue}>{pr.base}</span></div>{/if}
		<div class={kv}><span class={kvKey}>updated</span><span class={kvValue}>{pr.age} ago</span></div>
		<div class={kv}><span class={kvKey}>unread</span><span class={kvValue}>{pr.unread || 'no'}</span></div>
		{#if meta}{@render meta()}{/if}
	</div>
</aside>

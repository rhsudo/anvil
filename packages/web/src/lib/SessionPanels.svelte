<!--
	What a session asks of the reader beside its terminal: a proposal (the interview, the facts, or an issue or plan to
	review), a group's steps with what finish_group runs, or the issue just approved (Save). Beside the terminal on
	the session's own page; below it in the dock, with a divider to drag and its own scroll; filling a pane of its own in
	the inbox.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { btn, press } from '@anvil/design-system';
	import { goal } from './api.ts';
	import { Approved } from './proposals/approved.svelte.ts';
	import DesktopFacts from './proposals/DesktopFacts.svelte';
	import DesktopInterview from './proposals/DesktopInterview.svelte';
	import DesktopReview from './proposals/DesktopReview.svelte';
	import { keyOf } from './proposals/drafts.svelte.ts';
	import GroupSteps from './GroupSteps.svelte';
	import IssueActions from './IssueActions.svelte';
	import { isLive } from './consoleLayout.ts';
	import { proposals } from './issues.svelte.ts';
	import { assistant } from './mode.svelte.ts';
	import { stallLabel } from './stall.ts';
	import { finishingText } from '#lib/finishing.ts';
	import { openSession, reviewWaitsFor, sessionName, sessions } from './terminals.svelte.ts';
	import type { Issue } from '../client/anvil/v1/issue_pb.ts';
	import type { TerminalSession } from '../client/anvil/v1/terminal_pb.ts';

	let {
		id,
		s,
		below = false,
		fill = false
	}: {
		id: string;
		s?: TerminalSession;
		/** In the dock: under the terminal. */ below?: boolean;
		/** A pane of its own (the inbox): its full width, nothing beside it to resize against. */ fill?: boolean;
	} = $props();

	const proposal = $derived(proposals.list.find((p) => p.sessionId === id));
	const proposer = $derived(proposal?.goalId ? sessions.list.find((x) => x.id === proposal.sessionId) : undefined);
	const live = $derived(!!s && isLive(s));
	const steps = $derived(s?.purpose === 'work' && !!s.steps.length);
	const stalled = $derived(!!s?.stallSinceMs);
	const waitsFor = $derived(s ? reviewWaitsFor(s.goalId) : '');

	// After an approval the proposal leaves the list; its issue stays beside the terminal for Save.
	const approved = new Approved(() => id, () => !!proposal);

	let error = $state('');
	async function act(call: () => Promise<unknown>) {
		error = '';
		try {
			await call();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}
	// Below the terminal: its height, dragged on the divider and kept in the browser; the terminal keeps the rest.
	const KEY = 'anvil.dock.panelHeight';
	let height = $state(Number(globalThis.localStorage?.getItem(KEY)) || 280);
	let box = $state<HTMLElement>();
	function resize(e: PointerEvent) {
		const start = e.clientY;
		const from = height;
		// The terminal keeps about ten rows; the panel keeps room for its buttons.
		const most = (box?.parentElement?.clientHeight ?? 600) - 180;
		const move = (m: PointerEvent) => (height = Math.min(Math.max(from + start - m.clientY, 120), Math.max(most, 120)));
		const up = () => {
			removeEventListener('pointermove', move);
			removeEventListener('pointerup', up);
			localStorage.setItem(KEY, String(Math.round(height)));
		};
		addEventListener('pointermove', move);
		addEventListener('pointerup', up);
	}

	// Steps fold to their bar and open again; kept in the browser, for every group.
	const FOLD = 'anvil.session.stepsFolded';
	let folded = $state(globalThis.localStorage?.getItem(FOLD) === '1');
	function fold(to: boolean) {
		folded = to;
		localStorage.setItem(FOLD, to ? '1' : '');
	}
	const shut = $derived(folded && !proposal && !!steps);

	// Beside the terminal (a session's own page): its width, dragged on its left edge and kept in the browser.
	const WIDE = 'anvil.session.panelWidth';
	let width = $state(Number(globalThis.localStorage?.getItem(WIDE)) || 448);
	function widen(e: PointerEvent) {
		const start = e.clientX;
		const from = width;
		// The terminal keeps about forty columns.
		const most = (box?.parentElement?.clientWidth ?? 1200) - 360;
		const move = (m: PointerEvent) => (width = Math.min(Math.max(from + start - m.clientX, 280), Math.max(most, 280)));
		const up = () => {
			removeEventListener('pointermove', move);
			removeEventListener('pointerup', up);
			localStorage.setItem(WIDE, String(Math.round(width)));
		};
		addEventListener('pointermove', move);
		addEventListener('pointerup', up);
	}
</script>

<!-- Quiet mode: no agent's proposal or step shows; they are kept, and show again in Assistant mode. -->
{#if (proposal || steps || approved.issue || stalled) && assistant()}
	<div
		bind:this={box}
		class={fill
			? 'relative flex min-h-0 flex-1 flex-col overflow-auto bg-background p-2'
			: below
				? `relative flex flex-none flex-col overflow-auto border-t border-border p-3 ${shut ? 'pt-0' : 'min-h-[120px]'}`
				: 'relative flex min-h-0 shrink-0 flex-col border-l border-border bg-background p-2'}
		style:height={below && !shut ? `${height}px` : undefined}
		style:width={below || fill ? undefined : shut ? 'auto' : `${width}px`}
		style:max-height={below ? 'calc(100% - 180px)' : undefined}
		data-testid="session-panels"
	>
		<!-- The divider to drag, with a grip so it can be found; none while the steps are folded. -->
		{#if shut || fill}
			<!-- folded, or a pane of its own: nothing to resize -->
		{:else if below}
			<!-- svelte-ignore a11y_no_static_element_interactions -->
			<div class="group/h sticky -top-3 z-[1] -mx-3 -mt-3 mb-1 grid h-3 flex-none cursor-row-resize place-items-center bg-card hover:bg-muted/60" onpointerdown={resize} title="Drag to resize">
				<span class="h-1 w-10 rounded-full bg-border group-hover/h:bg-primary"></span>
			</div>
		{:else}
			<!-- svelte-ignore a11y_no_static_element_interactions -->
			<div class="group/h absolute inset-y-0 left-0 z-[1] grid w-2 cursor-col-resize place-items-center hover:bg-muted/60" onpointerdown={widen} title="Drag to resize">
				<span class="h-10 w-1 rounded-full bg-border group-hover/h:bg-primary"></span>
			</div>
		{/if}
		{#if s?.stallSinceMs}
			<p class="m-0 {below ? 'px-1 pb-2' : 'p-2'} text-[length:var(--type-control)] text-[var(--ds-warning)]" data-testid="session-stall" role="status">{stallLabel(s.purpose === 'review', s.stallSinceMs)}</p>
		{/if}
		{#if proposer}
			<p class="m-0 pb-1 text-[length:var(--type-caption)] text-muted-foreground">Proposed by <button type="button" class="underline" onclick={() => openSession(proposer.id)}>{sessionName(proposer)}</button></p>
		{/if}
		{#if proposal}
			<aside class="min-h-0">
				{#key keyOf(proposal)}
					{#if proposal.kind === 'interview'}<DesktopInterview {proposal} />
					{:else if proposal.kind === 'facts'}<DesktopFacts {proposal} />
					{:else}<DesktopReview {proposal} onapproved={approved.show} />{/if}
				{/key}
			</aside>
		{:else if steps && s}
			<aside class="flex flex-col gap-2 {below ? '' : shut ? 'h-full rounded-md border bg-card' : 'overflow-auto rounded-md border bg-card p-3'}" aria-label="Steps">
				{#if shut && !below}
					<!-- Folded beside the terminal: a strip to open them again. -->
					<button type="button" class="flex h-full items-start gap-2 px-1.5 py-3 text-[length:var(--type-control)] font-semibold hover:bg-muted/40 [writing-mode:vertical-rl]" aria-expanded="false" onclick={() => fold(false)}>Steps ›</button>
				{:else}
					<button type="button" class="flex items-center gap-2 text-left {below && shut ? 'pt-2.5' : ''}" aria-expanded={!shut} onclick={() => fold(!shut)}>
						<svg class="size-3.5 shrink-0 text-muted-foreground {shut ? '-rotate-90' : ''}" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
						<h2 class="m-0 text-lg font-semibold">Steps</h2>
						<span class="font-mono text-[11px] text-muted-foreground">{s.steps.filter((x) => x.doneMs).length}/{s.steps.length}</span>
						{#if s.finishing}<span class="text-[length:var(--type-caption)] text-muted-foreground">· finishing</span>{/if}
					</button>
				{/if}
				{#if !shut}
				<GroupSteps goalId={s.goalId} steps={s.steps} running={live} verifying={s.verifying} />
				{#if s.finishing}
					<div class="flex items-center gap-2" data-testid="finishing">
						<span class="text-[length:var(--type-control)]" role="status">{finishingText(s.finishing, waitsFor)}</span>
						<button type="button" class={btn()} onclick={press(() => act(() => goal.stopFinish({ goalId: s.goalId })))}>Stop</button>
					</div>
				{/if}
				{/if}
			</aside>
		{:else if approved.issue}
			<aside class="flex flex-col gap-2 {below ? '' : 'rounded-md border bg-card p-3'}" aria-label="Approved issue">
				<h2 class="text-lg font-semibold">{approved.issue.title}</h2>
				<IssueActions issue={approved.issue} onchange={(i: Issue) => (approved.issue = i)} />
				<a class="text-[length:var(--type-control)] underline" href="{resolve('/local/issue')}?id={encodeURIComponent(approved.issue.id)}">Open the issue</a>
			</aside>
		{/if}
		{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
	</div>
{/if}

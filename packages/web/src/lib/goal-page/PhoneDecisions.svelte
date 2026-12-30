<!-- A goal's decisions on a phone: every version of each kind, a fold each, with what was decided and by whom; then the
     corrections. Its behaviour is state.svelte.ts's. -->
<script lang="ts">
	import { Icon, phone, press } from '@anvil/design-system';
	import Challenges from '#lib/Challenges.svelte';
	import { fences } from '#lib/diagrams/fences.ts';
	import { openSession, sessionName } from '#lib/terminals.svelte.ts';
	import type { GoalStage } from '../../client/anvil/v1/goal_pb.ts';
	import { decidedBy, decision, KINDS, listOf, versionLabel } from './record.ts';
	import type { GoalPage } from './state.svelte.ts';

	let { view }: { view: GoalPage } = $props();

	const { got, busy } = $derived(view);
	const quiet = 'text-[13px] text-muted-foreground';
	const named = (s: GoalStage) => (s.stage === 'draft' || s.stage === 'review' ? versionLabel(s.stage, s.n, s.json) : `Version ${s.n}`);
	const box = 'rounded-[var(--ds-phone-radius)] border border-border bg-card px-3.5 py-3';
</script>

{#snippet copy(text: string, what: string)}
	<button type="button" class="{phone.iconBtn} text-muted-foreground" aria-label={view.copied === text ? 'Copied' : `Copy ${what}`} onclick={() => view.copy(text)}><Icon name={view.copied === text ? 'check' : 'copy'} size={18} /></button>
{/snippet}

{#each view.kinds as kind (kind)}
	<section aria-label={KINDS[kind] ?? kind}>
		<div class={phone.caption}><h2 class={phone.heading}>{KINDS[kind] ?? kind}</h2></div>
		<div class="border-t border-border">
			{#each (got?.stages ?? []).filter((s) => s.stage === kind) as s (s.n)}
				{@const by = decidedBy(got, s)}
				{@const from = view.proposedBy(s.json)}
				{@const list = listOf(s.stage, s.json)}
				<details class="border-b border-border px-4" data-testid="stage">
					<summary class="flex min-h-[52px] cursor-pointer list-none items-center gap-2.5 py-2 [&::-webkit-details-marker]:hidden">
						<span class="min-w-0 flex-1 font-[550]">{named(s)}</span>
						<span class="text-right {quiet}">{decision(s.stage, s.json)}{by ? ` by ${by}` : ''}</span>
						<Icon name="chevron-down" size={18} class="flex-none text-muted-foreground" />
					</summary>
					<div class="flex items-center justify-between gap-2">
						{#if from}<button type="button" class="min-h-11 min-w-0 truncate text-left underline {quiet}" onclick={() => openSession(from.id)}>From {sessionName(from)}</button>{:else}<span></span>{/if}
						{@render copy(s.markdown, 'this version')}
					</div>
					<div class="pb-4">
						{#if list.facts.length}
							<ol class="flex flex-col gap-2" aria-label="Facts">
								{#each list.facts as f (f.id)}
									<li class={box} data-testid="fact-card">
										<p class="[overflow-wrap:anywhere]"><span class="mr-1 font-mono text-[13px] text-muted-foreground">{f.id}</span>{f.text}</p>
										{#if f.test}<p class="mt-1 font-mono text-[12px] text-muted-foreground [overflow-wrap:anywhere]">{f.test}</p>{/if}
									</li>
								{/each}
							</ol>
							{#if list.feedback}<p class="mt-3 whitespace-pre-wrap [overflow-wrap:anywhere]" data-testid="facts-feedback">{list.feedback}</p>{/if}
						{:else if list.challenges.length}
							<Challenges challenges={list.challenges} />
						{:else if list.groups.length}
							<ol class="flex flex-col gap-2" aria-label="Groups">
								{#each list.groups as x (x.n)}
									<li class={box} data-testid="group-card">
										<p class="[overflow-wrap:anywhere]"><span class="mr-1 font-mono text-[13px] text-muted-foreground">{x.n}</span>{x.title}</p>
										<p class={quiet}>{x.steps.length} {x.steps.length === 1 ? 'step' : 'steps'}{x.facts.length ? ` · ${x.facts.length === 1 ? 'fact' : 'facts'} ${x.facts.join(', ')}` : ''}</p>
									</li>
								{/each}
							</ol>
						{:else}
							<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
							<div {@attach fences} class="anvil-markdown [overflow-wrap:anywhere]">{@html s.html}</div>
						{/if}
					</div>
				</details>
			{/each}
		</div>
	</section>
{/each}

<section aria-label="Corrections">
	<div class={phone.caption}><h2 class={phone.heading}>Corrections</h2></div>
	<ul class="flex flex-col gap-2.5 px-4">
		{#each got?.corrections ?? [] as c (c.createdMs)}
			<li class={box} data-testid="correction">
				<div class="flex items-center justify-between"><span class={quiet}>{new Date(Number(c.createdMs)).toLocaleDateString()}</span>{@render copy(c.text, 'this correction')}</div>
				<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
				<div {@attach fences} class="anvil-markdown [overflow-wrap:anywhere]">{@html c.html}</div>
				{#if c.replaces}<p class="mt-2 [overflow-wrap:anywhere] {quiet}">(replaces “{c.replaces}”)</p>{/if}
				{#if c.accepted}
					<p class="mt-2 {quiet}">Accepted: review sessions check this wording.</p>
				{:else if c.issueId && c.replaces}
					<button type="button" class="{phone.btn('default', true)} mt-2.5" disabled={busy} onclick={press(() => view.acceptCorrection(c.issueId))}>Accept</button>
				{/if}
			</li>
		{:else}
			<li class="text-[14px] text-muted-foreground">None. A correction fixes something the plan got wrong.</li>
		{/each}
	</ul>
	<div class="px-4 pt-3"><button type="button" class="{phone.btn()} w-full" aria-haspopup="dialog" onclick={() => ((view.error = ''), (view.adding = true))}>Add a correction</button></div>
</section>

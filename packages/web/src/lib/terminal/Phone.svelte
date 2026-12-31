<!--
	A session's page on a phone: its live terminal, or its last screen and why it stopped, with every action in the top
	bar's menu. Its behaviour is session.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { EmptyState, Icon, PhoneRow, PhoneSheet, PhoneSwitch, phone, press } from '@anvil/design-system';
	import { isLive, stateLabel } from '#lib/consoleLayout.ts';
	import { finishingText } from '#lib/finishing.ts';
	import { waiting } from '#lib/issues.svelte.ts';
	import { mode } from '#lib/mode.svelte.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import { stallLabel } from '#lib/stall.ts';
	import { reviewWaitsFor, sessionPlace } from '#lib/terminals.svelte.ts';
	import { Mode } from '../../client/anvil/v1/settings_pb.ts';
	import { cancelQuestion, crashText, restText } from './actions.ts';
	import PhoneSteps from './PhoneSteps.svelte';
	import type { Piece } from './links.ts';
	import PhoneTerminal from './PhoneTerminal.svelte';
	import { TEXT_SIZES, type SessionPage } from './session.svelte.ts';
	import { linkTo } from './view.svelte.ts';

	let { session }: { session: SessionPage } = $props();

	const { s, hidden, does, approved } = $derived(session);

	let menu = $state(false);
	/** What Cancel asked, kept while its sheet is open. */
	let asked = $state<ReturnType<typeof cancelQuestion>>();
	let asking = $state(false);
	let live = $state<{ text: () => Piece[] }>();
	/** The terminal's text, while Select text shows it. */
	let text = $state.raw<Piece[]>([]);
	let selecting = $state(false);
	let copied = $state('');
	let stepping = $state(false);
	const steps = $derived(s?.purpose === 'work' ? s.steps : []);
	const finishing = $derived(s?.finishing ? finishingText(s.finishing, reviewWaitsFor(s.goalId)) : '');

	/** The menu's actions, in the computer's order. */
	const rows = $derived.by(() => {
		const { stop, start, queue, pause, restart, resume, close } = does;
		const all: { title: string; sub?: string; call?: () => Promise<unknown> }[] = [
			{ title: 'Close', call: close },
			{ title: session.fresh ? 'Start goal' : 'Resume goal', sub: 'Goes on in this session', call: start },
			{ title: 'Add to queue', sub: 'The work queue starts it at its turn', call: queue },
			{ title: 'Pause', call: pause },
			{ title: 'Restart', sub: 'Ends the CLI and reopens the same conversation. A group it builds stays as it is.', call: restart },
			{ title: 'Resume', call: resume },
			{ title: 'Stop', call: stop }
		];
		return all.flatMap(({ call, ...row }) => (call ? [{ ...row, call }] : []));
	});
	/** The menu closes once it is done; a refusal shows on the page. */
	async function run(call: () => Promise<unknown>) {
		await session.act(call);
		menu = false;
	}
	function select(its = live?.text() ?? []) {
		menu = false;
		copied = '';
		text = its;
		selecting = true;
	}
	/** The sheet opens at the text's end, as the terminal does, or at what was held, selected. */
	const atEnd = (el: HTMLElement) => {
		const frame = requestAnimationFrame(() => el.scrollIntoView({ block: 'end' }));
		return () => cancelAnimationFrame(frame);
	};
	const atHeld = (el: HTMLElement) => {
		const frame = requestAnimationFrame(() => {
			el.scrollIntoView({ block: 'center' });
			getSelection()?.selectAllChildren(el);
		});
		return () => cancelAnimationFrame(frame);
	};
	const note = 'flex-none border-b border-border px-4 py-2 font-sans text-[14px] leading-[1.4]';
	const warning = `${note} text-[var(--ds-warning)]`;
</script>

{#if hidden}
	{#if mode.known}<EmptyState title={mode.current === Mode.PAIR ? 'This session is hidden in Pair mode.' : 'This session is hidden in Quiet mode.'} text="It is kept, and shows again in Assistant mode." />{/if}
{:else}
	<TopBar sub={s ? [s.title && sessionPlace(s), s.state && stateLabel(s)].filter(Boolean).join(' · ') : undefined}>
		<button type="button" class={phone.iconBtn} aria-label="Session menu" aria-haspopup="dialog" onclick={() => (menu = true)}><Icon name="more" size={22} /></button>
	</TopBar>
	<div class="flex h-full min-h-0 flex-col">
		{#if session.error}<p role="alert" class="{note} text-[var(--ds-danger)]">{session.error}</p>{/if}
		{#if s && waiting(s.id)}
			<a class="{phone.row(true)} flex-none font-[550] text-[var(--ds-warning)]" href="{resolve('/inbox')}?proposal={encodeURIComponent(s.id)}&from=session"><span class={phone.rowText}>It waits for your answer</span><Icon name="chevron-right" size={18} /></a>
		{/if}
		{#if s && !waiting(s.id) && steps.length}
			<button type="button" class="{phone.row(true)} flex-none" aria-haspopup="dialog" onclick={() => (stepping = true)}>
				<span class={phone.rowText}><span class="font-[550]">Steps {steps.filter((x) => x.doneMs).length}/{steps.length}</span>{#if finishing}<span class="block truncate text-[13px] text-muted-foreground">{finishing}</span>{/if}</span><Icon name="chevron-right" size={18} />
			</button>
		{:else if s && !waiting(s.id) && approved.issue}
			<section class="{phone.row(true)} flex-none" aria-label="Approved issue">
				<a class="{phone.rowText} flex min-h-11 flex-col justify-center" href="{resolve('/local/issue')}?id={encodeURIComponent(approved.issue.id)}"><span class="truncate font-[550]">{approved.issue.title}</span><span class="text-[13px] text-muted-foreground" role="status">{approved.waits ? 'Approved, not saved yet.' : 'Saved in Anvil.'}</span></a>
				{#if approved.waits}<button type="button" class={phone.btn('primary', true)} disabled={approved.busy} onclick={press(approved.save)}>Save</button>{/if}
			</section>
			{#if approved.error}<p role="alert" class="{note} text-[var(--ds-danger)]">{approved.error}</p>{/if}
		{/if}
		{#if s?.stallSinceMs}<p role="status" class={warning}>{stallLabel(s.purpose === 'review', s.stallSinceMs)}</p>{/if}
		{#if s?.heldSinceMs}<p role="status" class={warning}>Anvil's messages wait: the prompt holds unsent text</p>{/if}
		{#if s?.folderGone}<p role="status" class={warning}>Its folder is gone.</p>{/if}
		{#if s?.state === 'crashing'}<p role="alert" class={warning}>{crashText(s)}</p>{/if}
		{#if !s || s.running}
			{#key session.id}<PhoneTerminal bind:this={live} {session} onhold={select} />{/key}
		{:else}
			<p role="status" class="{note} text-muted-foreground">{s.state === 'waiting' ? `${stateLabel(s)}. ` : ''}{restText(s)}</p>
			{#if s.state !== 'waiting'}<pre class="min-h-0 flex-1 overflow-auto bg-black p-2 pb-[max(env(safe-area-inset-bottom),8px)] font-code text-white" style:font-size="{session.textSize}px" data-testid="last-screen">{s.lastScreen}</pre>{/if}
		{/if}
	</div>

	<PhoneSheet title="Session" flush bind:open={menu}>
		<div class={phone.field()}>
			<span class={phone.fieldText}><span class={phone.fieldLabel}>Text size</span></span>
			<button type="button" class={phone.btn('default', true)} aria-label="Smaller text" disabled={session.textSize <= TEXT_SIZES.least} onclick={() => session.resizeText(-1)}>A−</button>
			<output class="w-7 text-center" aria-label="Text size">{session.textSize}</output>
			<button type="button" class={phone.btn('default', true)} aria-label="Larger text" disabled={session.textSize >= TEXT_SIZES.most} onclick={() => session.resizeText(1)}>A+</button>
		</div>
		{#if !s || s.running}<PhoneRow one title="Select text" onclick={() => select()} />{/if}
		{#each rows as r (r.title)}<PhoneRow one title={r.title} sub={r.sub} disabled={session.busy} onclick={press(() => run(r.call))} />{/each}
		{#if does.updates}
			<PhoneSwitch label="PR updates" help="Anvil types one line into the session when its group's CI, AI review or PR changes" checked={s?.notify} onchange={(on: boolean) => session.act(() => does.updates!(on))} />
		{/if}
		{#if session.goalId}<PhoneRow one title="Open its goal" href="{resolve('/local/goal')}?id={encodeURIComponent(session.goalId)}" />{/if}
		{#if session.queued}<PhoneRow one title="In the work queue" href={resolve('/work')} />{/if}
		{#if s && !s.folderGone}<PhoneRow one title="See its changes" href="{resolve('/local/review')}?path={encodeURIComponent(s.cwd)}" />{/if}
		{#if s && does.cancel}
			<PhoneRow
				one
				tone="danger"
				disabled={session.busy}
				title={s.group ? `Cancel group ${s.group}` : 'Cancel'}
				onclick={press(async () => {
					asked = cancelQuestion(s);
					if (!asked) return run(() => does.cancel!(0));
					menu = false;
					asking = true;
				})}
			/>
		{/if}
	</PhoneSheet>
	<PhoneSheet title="Text" bind:open={selecting}>
		{#if selecting}
			<div class="sticky top-0 flex items-center gap-3 bg-popover pb-2">
				<p class="min-w-0 flex-1 text-[14px] text-muted-foreground" role="status">{copied || 'Hold on a word to select.'}</p>
				<button type="button" class={phone.btn('default', true)} onclick={() => navigator.clipboard.writeText(text.map((p) => p.text).join('')).then(() => (copied = 'Copied.'), () => (copied = 'Could not copy. Select the text instead.'))}>Copy all</button>
			</div>
			<pre class="font-code text-[13px] leading-[1.45] whitespace-pre-wrap select-text [overflow-wrap:anywhere]" data-testid="terminal-text" {@attach text.some((p) => p.held) ? undefined : atEnd}>{#each text as p, i (i)}{#if p.url}<a class="underline underline-offset-2" {...linkTo(p.url)} {@attach p.held && atHeld}>{p.text}</a>{:else if p.held}<span {@attach atHeld}>{p.text}</span>{:else}{p.text}{/if}{/each}</pre>
		{/if}
	</PhoneSheet>
	<PhoneSheet title="Steps" bind:open={stepping}>
		{#if session.error}<p role="alert" class="pb-2 text-[14px] text-[var(--ds-danger)]">{session.error}</p>{/if}
		{#if finishing}
			<div class="mb-3 flex items-center gap-3 border-b border-border pb-3" data-testid="finishing">
				<p class="min-w-0 flex-1 text-[14px]" role="status">{finishing}</p>
				<button type="button" class={phone.btn('danger', true)} onclick={press(session.stopFinish)}>Stop</button>
			</div>
		{/if}
		{#if s}<PhoneSteps goalId={s.goalId} {steps} running={isLive(s)} verifying={s.verifying} />{/if}
	</PhoneSheet>
	<PhoneSheet title={asked?.title ?? ''} bind:open={asking}>
		<div class="flex flex-col gap-3">
			<p>{asked?.says}</p>
			{#if asked?.drops.length}
				<ul class="list-disc pl-5">
					{#each asked.drops as d (d)}<li>{d}</li>{/each}
				</ul>
			{/if}
			<p class="text-muted-foreground">{asked?.note}</p>
			<div class={phone.btns}>
				<button type="button" class={phone.btn()} onclick={() => (asking = false)}>{asked?.keep}</button>
				<button
					type="button"
					class={phone.btn('danger')}
					disabled={session.busy}
					onclick={press(async () => {
						const { cancel } = does;
						if (cancel && asked) await run(() => cancel(asked!.group));
						asking = false;
					})}>{asked?.go}</button
				>
			</div>
		</div>
	</PhoneSheet>
{/if}

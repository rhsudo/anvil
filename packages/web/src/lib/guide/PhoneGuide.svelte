<!--
	The guide on a phone: its setup, pi's run, then the list of its sections; or one section, on a screen of its own, whose
	files open in the diff. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { untrack } from 'svelte';
	import { resolve } from '$app/paths';
	import { PhoneRow, PhoneSelect, PhoneSwitch, PhoneTextField, phone } from '@anvil/design-system';
	import { fences } from '#lib/diagrams/fences.ts';
	import SvgIllustration from '#lib/illustration/SvgIllustration.svelte';
	import PiLog from '#lib/PiLog.svelte';
	import { noun } from '#lib/comments.svelte.ts';
	import type { Tabbed } from '#lib/pr/tabs.svelte.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import type { Evidence } from '../../client/anvil/v1/guide_pb.ts';
	import { head, STYLE_HELP, STYLES, tokens } from './state.svelte.ts';

	let { view }: { view: Tabbed } = $props();

	const guide = $derived(view.guide);
	const { now, current, writing, setup, options, chosen, levels, drawing, planned, stopped } = $derived(guide);
	/** The open section, from 0. */
	const at = $derived(view.section - 1);
	const section = $derived(current?.sections[at]);

	let workOpen = $state(false);
	const s = (n: number, one: string) => `${n} ${one}${n === 1 ? '' : 's'}`;
	const keepPlace = (el: HTMLElement) => untrack(() => void (el.scrollTop = guide.place));
	/** Back from a file, the section is where it was left. */
	const keepSection = (el: HTMLElement) =>
		untrack(() => {
			if (guide.left?.section === at) el.scrollTop = guide.left.top;
			guide.left = undefined;
		});
	let scroller = $state<HTMLElement>();
	const leave = () => void (guide.left = { section: at, top: scroller?.scrollTop ?? 0 });
	function showCode(e: Evidence) {
		leave();
		void view.findingAt(e.filePath, e.startLine, e.startLine, `guide-${view.section}`);
	}

	const quiet = 'text-[14px] text-muted-foreground [overflow-wrap:anywhere]';
	const alert = 'text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
	const fold = 'flex min-h-11 cursor-pointer items-center';
	const page = 'min-h-0 flex-1 overflow-y-auto pb-6 font-sans text-[15px] leading-[1.5]';
	/** The picture's player is the desktop's: its controls grow to a thumb's size. */
	const thumbs =
		'[&_button]:min-h-11 [&_button]:min-w-11 [&_[role=option]]:min-h-11 [&_[role=group]]:flex-wrap [&_input]:h-11 [&_input]:text-[16px] [&_summary]:py-3.5';
</script>

{#snippet failures()}
	{#each guide.failed as f (f.section)}<p role="alert" class={alert}>Reviewed not saved{f.title ? ` for “${f.title}”` : ''}: {f.error}</p>{/each}
{/snippet}

{#if view.section}
	<TopBar sub={section ? `Section ${view.section} of ${current?.sections.length}` : 'Guide'} back={view.tabHref('guide')} />
	{#if section}
		{@const done = guide.reviewed(at)}
		{@const more = guide.unread(at) !== undefined}
		{#key at}
			<div class={page} data-testid="guide-section" bind:this={scroller} {@attach keepSection}>
				<div class="flex flex-col gap-3 p-4">
					<h2 class="text-[19px] leading-[1.3] font-[650] [overflow-wrap:anywhere]">{section.title}</h2>
					{#if section.picture?.state.case === 'ready'}
						<div class={thumbs}><SvgIllustration illustration={section.picture.state.value} onshowcode={showCode} /></div>
					{:else if section.picture?.state.case === 'drawing'}
						<p class="rounded-[var(--ds-phone-radius)] border border-dashed border-border p-4 {quiet}" role="status" data-testid="picture-drawing">
							{drawing[0] === at ? 'Drawing this picture now: several model calls, which can take minutes.' : `Picture waiting to be drawn, with ${drawing.indexOf(at)} ahead of it.`}
						</p>
					{:else if section.picture?.state.case === 'omitted'}
						<details class={quiet} data-testid="picture-omitted">
							<summary class={fold}>No picture</summary>
							<p>{section.picture.state.value}</p>
						</details>
					{/if}
					<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (crates/core/src/markdown.rs) -->
					<div {@attach fences} class="anvil-markdown [overflow-wrap:anywhere]">{@html section.overviewHtml}</div>
				</div>
				{#if section.files.length}
					<div class={phone.caption}><h3 class={phone.heading}>{s(section.files.length, 'file')}</h3></div>
					<ul class="border-t border-border" aria-label="Files in this section">
						{#each section.files as f (f.path)}
							{@const file = guide.fileOf(f.path)}
							<li>
								{#if file}
									<PhoneRow href={view.fileHref(f.path, `guide-${view.section}`)} onclick={leave} title={f.path} sub={[`+${file.additions} −${file.deletions}`, f.summary].filter(Boolean).join(' · ')} />
								{:else}
									<PhoneRow title={f.path} sub="Not in the {noun()}'s current changes" />
								{/if}
							</li>
						{/each}
					</ul>
				{/if}
			</div>
		{/key}
		<div class="{phone.foot} flex flex-col gap-2">
			{@render failures()}
			<div class="flex gap-2.5">
				{#if done}<button type="button" class={phone.btn()} onclick={() => guide.toggle(at)}>Not reviewed</button>{/if}
				<button type="button" class="{phone.btn('primary')} min-w-0 flex-1" onclick={() => view.readSection(at)}
					>{done ? (more ? 'Next section' : 'Back to the guide') : more ? 'Reviewed, next section' : 'Reviewed, back to the guide'}</button
				>
			</div>
		</div>
	{:else}
		<p class="p-4 font-sans text-[15px] text-muted-foreground" role="status">{now ? 'The guide has no such section now: it was written again.' : 'Reading the guide…'}</p>
	{/if}
{:else if writing}
	<div class="flex min-h-0 flex-1 flex-col gap-3 p-4 font-sans text-[15px]" data-testid="guide">
		<div class="flex items-center gap-3">
			<p class="min-w-0 flex-1" role="status">
				{#if writing.waiting}Waiting for the model ({writing.model})…{:else}Writing the guide with {writing.model}… <span class="font-mono tabular-nums">{guide.elapsed}</span>{/if}
			</p>
			<button type="button" class={phone.btn('default', true)} onclick={guide.cancel}>Cancel</button>
		</div>
		{#if guide.actionError}<p role="alert" class={alert}>{guide.actionError}</p>{/if}
		{#if guide.error}<p role="alert" class={alert}>{guide.error}</p><button type="button" class={phone.btn()} onclick={guide.retry}>Retry</button>{/if}
		{#if writing.chatId}{#key [writing.chatId, guide.tries].join()}<PiLog chatId={writing.chatId} fill />{/key}{/if}
	</div>
{:else}
	<div class={page} data-testid="guide" {@attach keepPlace} onscroll={(event) => (guide.place = event.currentTarget.scrollTop)}>
		{#if guide.error || !now || guide.actionError || now.state.case === 'failed' || now.state.case === 'tooLarge'}
			<div class="flex flex-col gap-3 border-b border-border p-4">
				{#if guide.error}
					<p role="alert" class={alert}>{guide.error}</p>
					<button type="button" class={phone.btn()} onclick={guide.retry}>Retry</button>
				{:else if !now}<p class="text-muted-foreground" role="status">Reading the guide…</p>{/if}
				{#if guide.actionError}<p role="alert" class={alert}>{guide.actionError}</p>{/if}
				{#if now?.state.case === 'failed'}
					{@const f = now.state.value}
					<p role="alert" class={alert}>The guide was not written. {f.message}</p>
					{#if f.chatId}
						<details class={quiet}>
							<summary class={fold}>What pi did</summary>
							<PiLog chatId={f.chatId} model={f.model} />
						</details>
					{:else if f.answer}
						<details class={quiet}>
							<summary class={fold}>What pi answered</summary>
							<pre class="font-code text-[13px] whitespace-pre-wrap [overflow-wrap:anywhere]">{f.answer}</pre>
						</details>
					{/if}
				{:else if now?.state.case === 'tooLarge'}
					{@const t = now.state.value}
					<p role="alert" class="text-[var(--ds-warning)]">This PR is about {tokens(t.promptTokens)} tokens; {t.model} takes {tokens(t.limit)}. Pick a larger model, or leave more files out.</p>
				{/if}
			</div>
		{/if}

		{#if guide.showSetup}
			<form
				aria-label="Guide setup"
				onsubmit={(e) => {
					e.preventDefault();
					void guide.generate();
				}}
			>
				<div class="flex flex-col gap-3 p-4">
					<h2 class="text-[19px] leading-[1.3] font-[650]">{current ? 'Write a new guide' : 'Write a guide for this PR'}</h2>
					<p class={quiet}>pi reads the changes and orders them into sections: the heart of the change first, glue last.</p>
					{#if guide.setupError}
						<p role="alert" class={alert}>{guide.setupError}</p>
						<button type="button" class={phone.btn()} onclick={guide.retry}>Retry</button>
					{:else if !setup}<p class={quiet} role="status">Reading the PR…</p>
					{:else if setup.unavailable}
						<p role="status">Guides are off: no model is set up. <span class={quiet}>{setup.unavailable}</span></p>
						<a class={phone.btn()} href="{resolve('/')}?section=ai">Set up in Settings</a>
					{/if}
				</div>
				{#if options && setup && !setup.unavailable}
					<div class={phone.fields}>
						<PhoneSelect label="Style" help={STYLE_HELP[options.style]} bind:value={options.style} options={STYLES.map(({ id, label }) => ({ value: id, label }))} />
						{#if options.style === 'custom'}
							<PhoneTextField label="Custom instructions" multiline placeholder="What the guide should cover, and how deep. Markdown." bind:value={options.customInstructions} />
						{/if}
						<PhoneSwitch label="Leave out noise" help="Whitespace, formatting, comments, widened imports" bind:checked={options.reduceNoise} />
						<PhoneSwitch label="Leave out generated files" bind:checked={options.excludeGenerated} />
						<PhoneSwitch label="Leave out tests" bind:checked={options.excludeTests} />
						<PhoneSwitch label="Draw pictures" help="After the guide is written, one section at a time, in the background. Each takes several minutes." bind:checked={options.drawPictures} />
						<PhoneTextField label="Leave out extensions" placeholder=".md .snap" autocomplete="off" bind:value={guide.extensions} />
						<PhoneSelect label="Model" bind:value={options.model} options={guide.models} />
						<PhoneSelect label="Thinking" bind:value={options.thinking} disabled={!levels.length} options={levels.map((l) => ({ value: l, label: l }))} />
					</div>
					<div class="flex flex-col gap-3 p-4">
						{#if chosen?.tooLarge}<p class="text-[var(--ds-warning)]">{chosen.tooLarge}</p>{/if}
						<button type="submit" class={phone.btn('primary')} disabled={!chosen || !!chosen.tooLarge}>Generate</button>
					</div>
				{/if}
				{#if current}<div class="flex flex-col px-4"><button type="button" class={phone.btn()} onclick={() => (guide.editing = false)}>Back to the guide</button></div>{/if}
			</form>
		{:else if current}
			<div class="flex flex-col gap-2 border-b border-border p-4">
				<h2 class="text-[19px] leading-[1.3] font-[650] [overflow-wrap:anywhere]">{current.title}</h2>
				{#if current.intent}<p class="[overflow-wrap:anywhere]">{current.intent}</p>{/if}
				<p class={quiet}>{guide.reviewedCount}/{current.sections.length} reviewed · {current.model} · {guide.written} · {head(current.headSha)}</p>
				{#if current.stale}<p role="status" class="text-[14px] text-[var(--ds-warning)]">Written on an older head: new commits are not in it.</p>{/if}
				{#if drawing.length}
					<p role="status" class={quiet} data-testid="pictures-progress">Pictures: {planned - drawing.length} of {planned} done, drawing “{current.sections[drawing[0]].title}”</p>
					<button type="button" class={phone.btn()} onclick={guide.cancel}>Stop drawing</button>
				{:else if stopped}
					<p class={quiet} data-testid="pictures-stopped">{s(stopped, 'picture')} stopped before {stopped === 1 ? 'it' : 'they'} finished</p>
					<button type="button" class={phone.btn()} disabled={guide.redrawing} onclick={guide.drawAgain}>Draw again</button>
				{/if}
				{@render failures()}
			</div>
			<ol aria-label="Sections">
				{#each current.sections as part, i (i)}
					{@const done = guide.reviewed(i)}
					<li><PhoneRow href={view.sectionHref(i)} title="{i + 1}. {part.title}" dot={done ? 'ok' : 'info'} sub="{done ? 'Reviewed' : 'Not reviewed yet'} · {s(part.files.length, 'file')}" /></li>
				{/each}
			</ol>
			<div class="flex flex-col gap-3 p-4">
				<button type="button" class={phone.btn()} onclick={guide.regenerate}>Regenerate</button>
				{#if current.unplaced.length}
					<section aria-label="Everything else">
						<h3 class="font-[550]">Everything else</h3>
						<p class={quiet}>Changed files the guide does not walk through, and why.</p>
						<ul class="mt-2 flex flex-col gap-2">
							{#each current.unplaced as u (u.path)}<li class={quiet}><code class="font-mono text-foreground">{u.path}</code> · {u.reason}</li>{/each}
						</ul>
					</section>
				{/if}
				{#if current.leftOut.length}
					<details class={quiet}>
						<summary class={fold}>{s(current.leftOut.length, 'hunk')} left out of the prompt as noise</summary>
						<ul class="flex flex-col gap-2">
							{#each current.leftOut as l (l.label)}<li><code class="font-mono text-foreground">{l.label}</code> · {l.reason}</li>{/each}
						</ul>
					</details>
				{/if}
				{#if current.chatId}
					<details class={quiet} ontoggle={(e) => (workOpen ||= e.currentTarget.open)}>
						<summary class={fold}>What pi did</summary>
						{#if workOpen}<PiLog chatId={current.chatId} model={current.model} />{/if}
					</details>
				{/if}
			</div>
		{/if}
	</div>
{/if}

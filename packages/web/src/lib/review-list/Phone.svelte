<!--
	The Review tab on a phone: the pull requests as rows, each with its menu; search in the top bar, and filters, sorting and
	saved views in one sheet. Its behaviour is state.svelte.ts's.
-->
<script lang="ts" module>
	/** How far the list was scrolled: Back is a link, so the browser doesn't bring the place back. */
	let place = 0;
</script>

<script lang="ts">
	import { resolve } from '$app/paths';
	import { EmptyState, Icon, PhoneRow, PhoneSelect, PhoneSheet, PhoneSwitch, PhoneTextField, briefingText, phone, prKey, type Tone } from '@anvil/design-system';
	import { assistant } from '#lib/mode.svelte.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import Title from '#lib/Title.svelte';
	import { prHref, type Choice, type ReviewList, type Row } from './state.svelte.ts';

	let { list }: { list: ReviewList } = $props();

	const { s, f, active } = $derived(list);
	let searchOpen = $state(false);
	const searchShows = $derived(searchOpen || !!list.query);
	let filtersOpen = $state(false);
	/** The PR whose menu is open, by its `prKey`: its row may change, or leave the list, while it is. */
	let menuKey = $state('');
	const menu = $derived(list.rows.find((r) => prKey(r) === menuKey));
	/** The menu shows when to snooze until. */
	let snoozing = $state(false);
	let snoozeAt = $state('');
	const snoozeUntil = $derived(Date.parse(snoozeAt));

	const keepPlace = (el: HTMLElement) => {
		el.scrollTop = place;
		const scrolled = () => (place = el.scrollTop);
		el.addEventListener('scroll', scrolled);
		return () => el.removeEventListener('scroll', scrolled);
	};

	function toggleSearch() {
		if (searchShows && list.query) list.search('');
		searchOpen = !searchShows;
	}
	function openMenu(row: Row) {
		snoozing = false;
		snoozeAt = '';
		menuKey = prKey(row);
	}
	/** Does it, then closes the menu: closed first, it would have no row. */
	const pick = (act: () => unknown) => () => {
		void act();
		menuKey = '';
	};

	const TAGS: Partial<Record<Tone, Parameters<typeof phone.tag>[0]>> = { ok: 'ok', warn: 'warn', danger: 'danger', info: 'info', review: 'info' };
	const about = (r: Row) =>
		[
			`#${r.number}`,
			r.repo,
			`+${r.add} −${r.del}`,
			r.age,
			r.conflict && 'Conflicts',
			r.checks && `${r.checks.passed}/${r.checks.total} checks`,
			r.unread && 'new since you read',
			r.backLine
		]
			.filter(Boolean)
			.join(' · ');
	const briefed = (r: Row) => !!(r.briefing?.summary || r.briefing?.error);
	const briefing = (r: Row) => r.briefing?.status === 'generating' || r.briefing?.status === 'queued';
	const alert = 'px-4 py-2 font-sans text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
	const quiet = 'px-4 py-2 font-sans text-[14px] text-muted-foreground';
	/** Beside a row, on its line. */
	const beside = 'flex flex-none items-center border-b border-border pr-1.5';
</script>

{#snippet select(c: Choice)}<PhoneSelect label={c.label} value={c.value} options={c.options} onchange={c.set} />{/snippet}

<!-- What was refused, where the reader is: a sheet covers the page. -->
{#snippet refused()}
	{#if list.actionError}<p role="alert" class={alert}>{list.actionError}</p>{/if}
{/snippet}

{#snippet entry(row: Row)}
	{@const url = row.source.member?.url ?? ''}
	<li data-testid="queue-row" data-url={row.url}>
		<div class="flex">
			<div class="min-w-0 flex-1">
				<PhoneRow title={row.title} sub={about(row)} href={row.href} dot={row.unread ? 'info' : undefined}>
					{#snippet right()}
						<span class="flex max-w-[40%] flex-none flex-col items-end gap-1.5">
							<span class="{phone.tag(TAGS[row.review.tone])} max-w-full text-right">{row.review.label || row.state}</span>
							{#if row.starred}<span role="img" aria-label="Starred" class="text-[13px] leading-none">★</span>{/if}
						</span>
					{/snippet}
				</PhoneRow>
			</div>
			<div class={beside}>
				<button type="button" class={phone.iconBtn} aria-label="Actions for #{row.number}" aria-haspopup="dialog" onclick={() => openMenu(row)}><Icon name="more" size={22} /></button>
			</div>
		</div>
		{#if assistant()}
			{#if list.briefErrors[url]}<p role="alert" class={alert}>{list.briefErrors[url]}</p>{/if}
			{#if row.briefing}
				{@const open = list.expanded === prKey(row)}
				<div class="border-b border-border bg-muted/30" data-testid="briefing">
					<button type="button" class="flex min-h-11 w-full touch-manipulation items-center gap-2 px-4 py-2 text-left font-sans text-[14px] text-muted-foreground" aria-expanded={open} onclick={() => list.toggleBriefing(row)}>
						<span class="min-w-0 flex-1 {open ? '' : 'line-clamp-2'}">{briefingText(row)}</span>
						<Icon name={open ? 'chevron-down' : 'chevron-right'} size={16} />
					</button>
					{#if open}
						<div class="flex flex-col gap-3 px-4 pb-4 font-sans text-[15px] leading-[1.5] [overflow-wrap:anywhere]" data-testid="briefing-detail">
							<!-- The line above says it, unless it says that a new one is being written. -->
							{#if row.briefing.summary && !briefingText(row).endsWith(row.briefing.summary)}<p class="whitespace-pre-wrap">{row.briefing.summary}</p>{/if}
							{#if row.briefing.error}<p class="text-[var(--ds-danger)]">{row.briefing.error}</p>{/if}
							{#if row.briefing.systems?.length}
								<p class="flex flex-wrap gap-1.5">{#each row.briefing.systems as system (system)}<span class={phone.tag()}>{system}</span>{/each}</p>
							{/if}
							{#if row.briefing.priorities?.length}
								<ul class="list-disc pl-5">{#each row.briefing.priorities as priority (priority)}<li>{priority}</li>{/each}</ul>
							{/if}
							{#if row.briefing.model}<p class="text-[13px] text-muted-foreground">Briefing model: {row.briefing.model}</p>{/if}
							<button type="button" class={phone.btn()} disabled={briefing(row)} onclick={() => list.brief(row)}>{briefed(row) ? 'Brief again' : 'Brief'}</button>
						</div>
					{/if}
				</div>
			{/if}
		{/if}
	</li>
{/snippet}

<Title page="Review" />
<TopBar sub={s ? `${active ? `${active.name} · ` : ''}${list.rows.length} of ${s.total}` : undefined}>
	<button type="button" class={phone.iconBtn} aria-label="Search" aria-expanded={searchShows} onclick={toggleSearch}><Icon name={searchShows ? 'close' : 'search'} size={22} /></button>
	<button type="button" class={phone.iconBtn} aria-label="Filters and views" aria-haspopup="dialog" onclick={() => (filtersOpen = true)}><Icon name="filter" size={22} /></button>
</TopBar>

<div class="flex h-full flex-col">
	{#if searchShows}
		<div class="flex-none border-b border-border bg-sidebar px-4 py-2" onfocusin={() => (list.searching = true)} onfocusout={() => (list.searching = false)}>
			<label class={phone.search}>
				<Icon name="search" size={18} />
				<input
					type="search"
					class={phone.searchInput}
					aria-label="Search pull requests"
					placeholder="Title, number, author…"
					value={list.query}
					oninput={(event) => list.search(event.currentTarget.value)}
					{@attach (el: HTMLElement) => {
						if (searchOpen) el.focus();
					}}
				/>
			</label>
		</div>
	{/if}

	<div class="min-h-0 flex-1 overflow-y-auto" data-testid="review-list" {@attach keepPlace}>
		{#if list.noForge}<PhoneRow title="Remote pull requests come from the Forgejo adapter" sub="Set it up in Settings. Local PRs are listed without it." icon="info" href="{resolve('/')}?section=forgejo" />{/if}
		{#if list.streamError}<p role="alert" class={alert}>Queue updates stopped: {list.streamError}. Retrying…</p>{/if}
		{#if !filtersOpen && !menu}{@render refused()}{/if}
		{#each list.failures() as p (p.id)}<p role="alert" class={alert}>{p.error}</p>{/each}

		<div class="flex items-center gap-3 px-4 pt-2 font-sans text-[13px] text-muted-foreground">
			<span class="min-w-0 flex-1" aria-live="polite" data-testid="sync">
				{#if !s}Connecting…{:else if s.sync?.status === 'checking'}Checking Forgejo…{:else if !list.noForge}{s.sync?.message || s.sync?.freshness}{/if}
			</span>
			<button type="button" class={phone.btn('default', true)} onclick={list.refresh}>Refresh</button>
		</div>

		{#if s?.chips.length}
			<div class="flex flex-wrap gap-2 px-4 pt-2" role="group" aria-label="Filters that are on">
				{#each s.chips as c (c.key)}
					<button type="button" class="{phone.btn('default', true)} max-w-full" aria-label="Clear {c.label}" onclick={() => list.clear(c.key)}><span class="truncate">{c.label}</span><Icon name="close" size={16} /></button>
				{/each}
				<button type="button" class={phone.btn('default', true)} onclick={() => list.clear()}>Clear all</button>
			</div>
		{/if}

		{#if f && s && assistant() && list.briefingShows}
			{@const b = list.briefings}
			<section aria-label="Briefings" data-testid="briefings" class="pt-3">
				{#if list.briefingRun}
					<div class="flex items-center gap-3 px-4 pb-3 font-sans text-[14px]">
						<span role="status" class="min-w-0 flex-1">{list.briefingRun}</span>
						<button type="button" class={phone.btn('default', true)} onclick={list.cancelBriefing}>Cancel</button>
					</div>
				{:else if list.briefingsOff}
					<PhoneRow title="Briefings are off: no model is set up" sub="{list.briefingsOff} Set one up in Settings." icon="info" href="{resolve('/')}?section=ai" />
				{:else if b?.toBrief}
					<div class="px-4 pb-3"><button type="button" class="{phone.btn('primary')} w-full" onclick={list.briefAll}>Brief {b.toBrief} PR{b.toBrief === 1 ? '' : 's'}</button></div>
				{/if}
				{#if list.briefingError || b?.error}<p role="alert" class={alert}>{list.briefingError || b?.error}</p>{/if}
				<div class={phone.fields}>
					<PhoneSelect label="Briefing" value={list.briefingChips.find((c) => c.on)?.value ?? 'all'} options={list.briefingChips} onchange={(v: string) => list.edit({ briefing: v })} />
				</div>
			</section>
		{/if}

		{#if f && s}
			{#if list.grouped}
				{#each list.groups as g (g.label)}
					<h2 class="{phone.heading} px-4 pt-5 pb-2">{g.label} ({g.count ?? g.rows.length})</h2>
					<ul class="border-t border-border">{#each g.rows as row (prKey(row))}{@render entry(row)}{/each}</ul>
				{/each}
			{:else if list.rows.length}
				<ul class="mt-3 border-t border-border" aria-label="Pull requests">{#each list.rows as row (prKey(row))}{@render entry(row)}{/each}</ul>
			{/if}
			{#if !list.rows.length}
				<EmptyState title={s.sync?.status === 'checking' ? 'Loading…' : 'No PRs match.'} text="Clear a filter, or widen the search." />
			{/if}

			{#each [{ name: 'Snoozed', prs: s.snoozed, testid: 'snoozed' }, { name: 'Muted', prs: s.muted, testid: 'muted' }] as group (group.testid)}
				<details class="border-b border-border">
					<summary class="flex min-h-[52px] items-center px-4 font-sans text-[15px] text-muted-foreground">{group.name} ({group.prs.length})</summary>
					<ul data-testid={group.testid}>
						{#each group.prs as p (p.member?.url)}
							{@const m = p.member}
							{#if m}
								<li class="flex">
									<div class="min-w-0 flex-1"><PhoneRow title={m.title} sub="#{m.number} · {m.repo}{'wakes' in p && p.wakes ? ` · ${p.wakes}` : ''}" href={prHref(m)} /></div>
									<div class={beside}>
										{#if group.testid === 'snoozed'}
											<button type="button" class={phone.btn('default', true)} aria-label="Unsnooze #{m.number}" onclick={() => list.unsnooze(m.url)}>Unsnooze</button>
										{:else}
											<button type="button" class={phone.btn('default', true)} aria-label="Unmute #{m.number}" onclick={() => list.mute(m.url, false)}>Unmute</button>
										{/if}
									</div>
								</li>
							{/if}
						{/each}
					</ul>
				</details>
			{/each}
		{/if}
	</div>
</div>

<PhoneSheet title={menu ? `${snoozing ? 'Snooze ' : ''}#${menu.number}` : ''} flush bind:open={() => !!menu, (open) => { if (!open) menuKey = ''; }}>
	{#if menu}
		{@const row = menu}
		{@render refused()}
		{#if snoozing}
			{#each list.presets as p (p.id)}
				<PhoneRow one title={p.label} sub={p.detail} onclick={pick(() => list.snooze(row, p.until, p.on))} />
			{/each}
			<div class={phone.field(true)}>
				<label for="snooze-until" class={phone.fieldLabel}>Until</label>
				<input id="snooze-until" type="datetime-local" class="{phone.input()} appearance-none" bind:value={snoozeAt} />
				<button type="button" class={phone.btn('primary')} disabled={!Number.isFinite(snoozeUntil)} onclick={pick(() => list.snooze(row, BigInt(snoozeUntil)))}>Snooze</button>
			</div>
			<p class={quiet}>Timed snoozes also end on a new review or review request.</p>
		{:else}
			<div class="border-b border-border px-4 pb-3 [overflow-wrap:anywhere]">
				<p class="font-[550]">{row.title}</p>
				<p class="mt-1 text-[13px] text-muted-foreground">{[row.author, row.role, row.draft && 'draft', ...(row.labels ?? []), ...(row.review.details ?? [])].filter(Boolean).join(' · ')}</p>
			</div>
			<PhoneRow one title={row.starred ? 'Unstar' : 'Star'} icon="star" onclick={pick(() => list.star(row))} />
			<PhoneRow
				one
				title="Snooze…"
				icon="clock"
				onclick={() => {
					list.loadPresets(row);
					snoozing = true;
				}}
			/>
			<PhoneRow one title="Mute" icon="archive" onclick={pick(() => list.mute(row.source.member?.url ?? '', true))} />
			{#if assistant() && !briefing(row)}<PhoneRow one title={briefed(row) ? 'Brief again' : 'Brief'} icon="comment" onclick={pick(() => list.brief(row))} />{/if}
			{#if row.url?.startsWith('http')}
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR on Forgejo -->
				<a class={phone.row(true)} href={row.url} target="_blank" rel="noreferrer"><Icon name="external" size={22} class="text-muted-foreground" /><span class="{phone.rowText} {phone.rowTitle}">Open in Forgejo</span></a>
			{/if}
		{/if}
	{/if}
</PhoneSheet>

<PhoneSheet title="Filters and views" flush bind:open={filtersOpen}>
	{@render refused()}
	{#if f && s}
		{#if s.views}
			<h3 class="{phone.heading} px-4 pb-2">Saved views</h3>
			<div class={phone.fields} role="group" aria-label="Saved views">
				<PhoneSelect
					label="View"
					value={list.activeId}
					options={[{ value: '', label: 'Queue' }, ...s.views.views.map((v) => ({ value: v.id, label: `${v.name} (${s.views?.counts[v.id] ?? 0})${s.views?.modified.includes(v.id) ? ' •' : ''}` }))]}
					onchange={(v: string) => list.view({ case: 'activate', value: v })}
				/>
				{#if active}
					{@const id = active.id}
					{#key id}<PhoneTextField label="Name" value={active.name} onchange={(name: string) => list.rename(name.trim())} />{/key}
					<div class="flex flex-wrap gap-2 border-b border-border px-4 py-3">
						{#if list.modified}
							<button type="button" class={phone.btn('primary', true)} onclick={() => list.view({ case: 'update', value: id })}>Update view</button>
							<button type="button" class={phone.btn('default', true)} onclick={() => list.view({ case: 'reset', value: id })}>Reset</button>
						{/if}
						<button type="button" class={phone.btn('default', true)} onclick={() => list.view({ case: 'duplicate', value: id })}>Duplicate</button>
						<button type="button" class={phone.btn('default', true)} onclick={() => list.view({ case: 'move', value: { id, offset: -1 } })}>Move up</button>
						<button type="button" class={phone.btn('default', true)} onclick={() => list.view({ case: 'move', value: { id, offset: 1 } })}>Move down</button>
						<button type="button" class={phone.btn('danger', true)} onclick={() => list.view({ case: 'delete', value: id })}>Delete view</button>
					</div>
				{/if}
				<form
					class="flex items-center gap-2 border-b border-border px-4 py-3"
					onsubmit={(event) => {
						event.preventDefault();
						void list.saveView();
					}}
				>
					<input class="{phone.input()} flex-1" aria-label="New view name" placeholder="Save as view…" maxlength="60" bind:value={list.newView} />
					<button type="submit" class={phone.btn('default', true)}>Save view</button>
				</form>
			</div>
		{/if}
		<h3 class="{phone.heading} px-4 pt-5 pb-2">Arrange</h3>
		<div class={phone.fields} role="group" aria-label="Arrange">
			{#each list.sorting as c (c.label)}{@render select(c)}{/each}
			<PhoneSwitch label="Starred first" checked={f.sort?.starredFirst ?? false} onchange={(v: boolean) => list.sortBy({ starredFirst: v })} />
			{@render select(list.grouping)}
		</div>
		<h3 class="{phone.heading} px-4 pt-5 pb-2">Filters</h3>
		<div class={phone.fields} role="group" aria-label="Filters">
			{#each list.filterBy as c (c.label)}{@render select(c)}{/each}
			<PhoneTextField label="Target branch" value={f.targetBranch} placeholder="release/*" autocomplete="off" onchange={(v: string) => list.edit({ targetBranch: v })} />
			{#each list.dates as c (c.label)}{@render select(c)}{/each}
			<PhoneSwitch label="Starred only" checked={f.starredOnly} onchange={(v: boolean) => list.edit({ starredOnly: v })} />
		</div>
		<div class="{phone.btns} px-4 pt-4">
			<button type="button" class={phone.btn()} onclick={() => list.clear()}>Clear all</button>
			<button type="button" class={phone.btn('primary')} onclick={() => (filtersOpen = false)}>Done</button>
		</div>
	{/if}
</PhoneSheet>

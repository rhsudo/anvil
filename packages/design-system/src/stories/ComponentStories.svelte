<script lang="ts">
	// Every component with its states. This file is the storybook: it imports the package's public surface exactly as
	// an app would, so a broken export or a missing class shows up here first.
	import {
		Badge,
		Banner,
		BarChart,
		LineChart,
		Donut,
		Heatmap,
		Sparkline,
		StatTile,
		Button,
		Checkbox,
		CheckboxField,
		CommandPalette,
		EmptyState,
		FilterChips,
		Icon,
		IconButton,
		Inspector,
		Kbd,
		KeyValue,
		Menu,
		OverviewLanes,
		PaneTitle,
		PRHeader,
		ProgressBar,
		Skeleton,
		press,
		Spinner,
		PRTabs,
		QueueTable,
		SearchField,
		SegmentedControl,
		SelectField,
		SettingsForm,
		Sheet,
		Sidebar,
		SplitButton,
		StatusBar,
		TabStrip,
		Tag,
		TextArea,
		TextField,
		Toast,
		Toolbar,
		prKey,
		type NavGroupData,
		type NavItemData,
		type SettingsSection,
		type IconName,
		type PullRequestData,
		type Tone
	} from '../index.ts';
	import StorySection from './StorySection.svelte';
	import {
		laneSlices,
		pulseActive,
		pulseDays,
		pulseTotal,
		speedPoints,
		burnupDays,
		burnupSeries,
		stateSlices,
		throughputBars,
		throughputMerged,
		weeks,
		filterChips,
		lanes,
		paletteResults,
		prs,
		visiblePrs,
		waiting,
		type StoryRow
	} from './data.ts';
	import { link } from '../classes.ts';

	const tones: Tone[] = ['open', 'draft', 'merged', 'closed', 'warn', 'danger', 'info', 'ok', 'review', 'muted'];
	const icons: IconName[] = ['overview', 'queue', 'folder', 'target', 'chat', 'settings', 'plus', 'search', 'filter', 'refresh', 'close', 'chevron-down', 'external', 'star', 'check', 'x', 'comment', 'file', 'terminal', 'branch', 'alert', 'info', 'panel', 'sun', 'moon', 'monitor', 'copy', 'trash', 'play', 'stop', 'arrow-up', 'arrow-down', 'clock'];

	let queueSort = $state<{ key: string; dir: 'asc' | 'desc' }>({ key: 'priority', dir: 'asc' });
	let selectedRow = $state<string | null>('rh/anvil#60');
	let expandedRow = $state<string | null>(null);
	let segment = $state('mine');
	let segment2 = $state('unified');
	let textValue = $state('rh/anvil');
	let areaValue = $state('The description is the public record.');
	let selectValue = $state('squash');
	let checkbox = $state(true);
	let prTab = $state('summary');
	let sheetOpen = $state(false);
	let paletteOpen = $state(false);
	let menuOpen = $state(false);
	let menuAnchor = $state<HTMLElement>();
	let toastMessage = $state('Link copied');
	let railCollapsed = $state(false);
	let waitingOpen = $state(false);
	let activeTab = $state('pr-60');
	let currentNav = $state('overview');
	let splitMode = $state('Set up goal');
	let splitCli = $state('Claude Code');
	const pick = (value: string, chosen: string) => ({ label: value, hint: value === chosen ? '✓' : undefined });
	const splitItems = $derived([
		{ caption: 'Mode' },
		{ ...pick('Set up goal', splitMode), onselect: () => (splitMode = 'Set up goal') },
		{ ...pick('One-shot', splitMode), onselect: () => (splitMode = 'One-shot') },
		{ caption: 'CLI' },
		{ ...pick('Claude Code', splitCli), onselect: () => (splitCli = 'Claude Code') },
		{ ...pick('pi', splitCli), onselect: () => (splitCli = 'pi') }
	]);

	const tabs = [
		{ id: 'pr-66', title: 'Tauri 3: the app', number: 66, status: 'checks' as const },
		{ id: 'pr-60', title: 'Group sessions 3a: groups run in their own worktree', number: 60, status: 'open' as const },
		{ id: 'pr-65', title: 'Tauri 2: the IPC dispatch', number: 65, status: 'closed' as const }
	];

	const navGroups: NavGroupData[] = [
		{
			caption: 'Review',
			items: [
				{ id: 'overview', label: 'Overview', icon: 'overview' as const, badge: '1', hot: true, href: '#overview' },
				{ id: 'queue', label: 'Queue', icon: 'queue', badge: '1' }
			]
		},
		{
			caption: 'Work',
			items: [
				{ id: 'local', label: 'Local', icon: 'folder', badge: '2' },
				{ id: 'goals', label: 'Goals', icon: 'target', badge: '0' },
				{ id: 'chat', label: 'Chat', icon: 'chat' }
			]
		}
	];
	const pinned: NavItemData[] = [{ id: 'settings', label: 'Settings', icon: 'settings' }];

	const statusItems = [
		{ id: 'health', label: 'server ok', beacon: 'ok' as const },
		{ id: 'model', label: 'model: review · idle', onclick: () => {} },
		{ id: 'term', label: 'terminals 2', menu: [{ label: 'pi · guide', hint: 'tauri-3-app' }, { label: 'cargo test', hint: 'main' }] },
		{ id: 'attention', label: '● 1 session wants you', separator: true }
	];

	const readiness = { label: 'Ready to merge', tone: 'ok' as Tone, details: ['Approved by rh.'] };
	const inspectorActions = [
		{ id: 'merge', label: 'Merge', primary: true },
		{ id: 'auto-merge', label: 'Merge when checks succeed', why: 'Its checks have passed.' },
		{ id: 'update-merge', label: 'Update branch by merge', why: 'The branch is up to date.' },
		{ id: 'update-rebase', label: 'Update branch by rebase', why: 'The branch is up to date.' },
		{ id: 'convert-draft', label: 'Convert to draft' },
		{ id: 'close', label: 'Close' }
	];

	const menuItems = [
		{ caption: 'Actions · head 6641257' },
		{ label: 'Merge', hint: 'waits for Forgejo' },
		{ label: 'Merge when checks succeed' },
		{ label: 'Update branch by merge' },
		{ label: 'Update branch by rebase' },
		{ separator: true },
		{ label: 'Delete branch', disabled: true, why: 'not your branch' },
		{ label: 'Review as…', disabled: true, why: 'one reviewer: you' }
	];

	const queueColumns = [
		{ id: 'star', label: '', width: '26px' },
		{ id: 'state', label: '', width: '20px' },
		{ id: 'title', label: 'Pull request', sortKey: 'title' },
		{ id: 'repo', label: 'Repository', sortKey: 'repo', width: '104px' },
		{ id: 'author', label: 'Author', sortKey: 'author', width: '70px' },
		{ id: 'role', label: 'Role', width: '112px' },
		{ id: 'review', label: 'Review', sortKey: 'status', width: '120px' },
		{ id: 'checks', label: 'Checks', width: '84px' },
		{ id: 'size', label: 'Size', sortKey: 'size', width: '96px' },
		{ id: 'age', label: 'Age', sortKey: 'updated', width: '78px' },
		{ id: 'actions', label: '', width: '132px' }
	];

	const settingsSections = [
		{ title: 'Connection', description: 'Where Anvil reads and writes; the token is never shown again.' },
		{ title: 'AI', description: 'Defaults for a new chat. pi runs with its own models.json.' },
		{ title: 'Code intelligence', description: 'Name the function around each change, and offer whole-function views.' }
	];
</script>

<div class="flex flex-col gap-8">
	<StorySection title="Button" note="A 32px control in sentence case. One primary per screen; a toggle carries aria-pressed.">
		<div class="flex flex-wrap items-center gap-2">
			<Button>Refresh</Button>
			<Button variant="primary">Merge</Button>
			<Button variant="secondary">Cancel</Button>
			<Button variant="ghost">Mute</Button>
			<Button variant="danger">Close PR</Button>
			<Button disabled>Disabled</Button>
			<Button pressed={true}>Pinned</Button>
			<Button variant="primary"><Icon name="refresh" size={12} />Refresh</Button>
		</div>
	</StorySection>

	<StorySection title="Split button" note="One action and its choices: the main part runs the chosen action, the right part (about 20%) opens a menu of choices. ArrowDown, Enter or Space on it opens the menu.">
		<div class="flex flex-wrap items-center gap-2">
			<SplitButton label="{splitMode} with {splitCli}" items={splitItems} onclick={() => {}} />
			<SplitButton variant="default" label="Set up goal with pi" items={splitItems} />
			<SplitButton label="Disabled" items={splitItems} disabled />
		</div>
	</StorySection>

	<StorySection title="Icon button, icons and keys" note="A glyph-only control carries its label as its accessible name. The icon set is one line-art family.">
		<div class="flex flex-col gap-4">
			<div class="flex items-center gap-2">
				<IconButton icon="refresh" label="Refresh" />
				<IconButton icon="close" label="Close" />
				<IconButton icon="settings" label="Settings" pressed={true} />
				<IconButton icon="trash" label="Delete" disabled />
				<Kbd keys="⌘K" /><Kbd keys="⌘B" /><Kbd keys="?" />
			</div>
			<div class="flex flex-wrap items-center gap-3">
				{#each icons as icon (icon)}<span class="flex items-center gap-1 font-mono text-[10px] text-muted-foreground"
						><Icon name={icon} size={16} />{icon}</span
					>{/each}
			</div>
		</div>
	</StorySection>

	<StorySection title="Badge and tag" note="A tone carries a word or a glyph, never colour alone. Badges are mono caps; tags are sans labels.">
		<div class="flex flex-col gap-3">
			<div class="flex flex-wrap items-center gap-2">
				{#each tones as tone (tone)}<Badge {tone}>{tone}</Badge>{/each}
			</div>
			<div class="flex flex-wrap items-center gap-2">
				<Tag>area:goals</Tag><Tag dot="var(--color-info)">area:app</Tag><Tag dot="var(--color-warning)">needs response</Tag>
			</div>
		</div>
	</StorySection>

	<StorySection title="Segmented control" note="Saved views, lanes, layouts: one choice at a time, in a 22px track.">
		<div class="flex flex-wrap items-center gap-3">
			<SegmentedControl
				items={[
					{ id: 'mine', label: 'Mine' },
					{ id: 'review', label: 'Review requested' },
					{ id: 'ready', label: 'Ready to merge' },
					{ id: 'stale', label: 'Sitting on me' }
				]}
				bind:value={segment}
				label="Saved views"
			/>
			<SegmentedControl
				items={[
					{ id: 'unified', label: 'Unified' },
					{ id: 'split', label: 'Split' },
					{ id: 'wrap', label: 'Wrap', disabled: true }
				]}
				bind:value={segment2}
				label="Layout"
			/>
			<SegmentedControl
				items={[
					{ id: 'merge', label: 'Merge', count: 2 },
					{ id: 'answer', label: 'Answer', count: 2 },
					{ id: 'review', label: 'Review', count: 3 },
					{ id: 'fix', label: 'Fix', count: 2 }
				]}
				value="merge"
				label="Lanes"
			/>
		</div>
	</StorySection>

	<StorySection title="Fields" note="Text, search, select and textarea share one 32px control surface; the help line is where validation lives. A select opens a themed list, not the OS one; an on/off setting is a switch.">
		<div class="grid max-w-[720px] gap-4 min-[900px]:grid-cols-2">
			<TextField bind:value={textValue} label="Watched repositories" help="owner/name, one per line" />
			<TextField value="" label="Forgejo base URL" placeholder="https://forgejo.example" error="A base URL is required." />
			<SearchField bind:value={textValue} label="Search the queue" placeholder="Search title, number, author…" />
			<SelectField
				bind:value={selectValue}
				label="Merge style"
				options={[
					{ value: 'squash', label: 'Squash' },
					{ value: 'merge', label: 'Merge commit' },
					{ value: 'rebase', label: 'Rebase' }
				]}
			/>
			<TextArea bind:value={areaValue} label="Commit message" help="Empty uses Forgejo's default." />
			<CheckboxField bind:checked={checkbox} label="Delete branch" />
			<SelectField label="Priority" quiet value="high" options={[{ value: 'high', label: 'High' }, { value: 'low', label: 'Low' }]} />
			<div class="flex flex-wrap items-center gap-4">
				<Checkbox checked>Viewed</Checkbox>
				<Checkbox>Step 2.1</Checkbox>
				<Checkbox disabled>Done elsewhere</Checkbox>
			</div>
		</div>
	</StorySection>

	<StorySection title="Empty state, banner and progress" note="A screen says what is missing and offers one action. A banner states a fact without hiding it.">
		<div class="flex flex-col gap-3">
			<EmptyState title="No goals yet" text="A goal starts from a saved issue: the interview, the fact sheet you accept, the plan you approve, then one group per pull request.">
				<Button variant="primary">Open Local › Issues</Button>
			</EmptyState>
			<Banner tone="warn" icon="alert">1 session wants you — open Local to see it.</Banner>
			<Banner tone="danger" icon="alert">Anvil's server stopped working: connection refused. Restart Anvil.</Banner>
			<Banner tone="info" icon="info">The merge waits for Forgejo, then the PR shows as it is after.</Banner>
			<div class="flex items-center gap-2">
				<span class="font-mono text-[12px] text-muted-foreground">4/6 checks</span>
				<ProgressBar value={66} label="Checks passed" />
			</div>
			<span class="flex items-center gap-2 font-sans text-[12px] text-muted-foreground"><Spinner label="Reading the checkout" /> Reading the checkout…</span>
			<!-- Pressed, it works for two seconds. -->
			<span><Button variant="primary" onclick={press(() => new Promise((done) => setTimeout(done, 2000)))}>Merge pull request</Button></span>
			<Skeleton lines={4} class="w-[320px]" />
			<KeyValue key="head" value="6641257" />
			<KeyValue key="base" value="main" />
		</div>
	</StorySection>

	<StorySection title="Toolbar and pane title" note="Every screen's actions in one 44px line; every pane's caption a quiet 12px label.">
		<div class="flex flex-col gap-3">
			<Toolbar title="Queue" sub="Review requested · 6 of 10">
				<SegmentedControl
					items={[
						{ id: 'mine', label: 'Mine' },
						{ id: 'review', label: 'Review requested' }
					]}
					value="review"
					label="Saved views"
				/>
				<Button><Icon name="filter" size={12} />Filters</Button>
				<Button>Refresh</Button>
			</Toolbar>
			<div class="border border-border">
				<PaneTitle title="Changed files" count={13}><span class="font-sans text-[12px] normal-case tracking-normal text-muted-foreground">all files viewed</span></PaneTitle>
				<PaneTitle title="Commits" count={4}></PaneTitle>
			</div>
		</div>
	</StorySection>

	<StorySection title="Sidebar and tab strip" note="The persistent 208px sidebar, or a 52px rail; the open PRs above the screen with their state dot.">
		<div class="flex h-[360px] overflow-hidden rounded-[var(--ds-radius)] border border-border">
			<Sidebar groups={navGroups} {pinned} current={currentNav} collapsed={railCollapsed} onNavigate={(id: string) => (currentNav = id)} onToggle={() => (railCollapsed = !railCollapsed)} />
			<div class="flex min-w-0 flex-1 flex-col">
				<TabStrip
					tabs={tabs}
					active={activeTab}
					onSelect={(id: string) => (activeTab = id)}
					onClose={() => {}}
					onNew={() => {}}
					onPalette={() => (paletteOpen = true)}
				/>
				<div class="grid flex-1 place-items-center bg-background font-sans text-[13px] text-muted-foreground">
					Screen content goes here.
				</div>
			</div>
		</div>
	</StorySection>

	<StorySection title="Status bar" note="What is running, and when it last looked: 24px, always visible. An item with streams behind it (runs, sessions) opens a menu upward to jump to one.">
		<div class="overflow-hidden rounded-[var(--ds-radius)] border border-border">
			<StatusBar items={statusItems}>
				{#snippet right()}
					<span>2 need you</span>
					<button type="button" class="flex h-full items-center rounded-[var(--ds-radius)] px-1 font-mono text-[11px] hover:bg-muted hover:text-foreground" title="Keyboard shortcuts — ?">?</button>
				{/snippet}
			</StatusBar>
		</div>
	</StorySection>

	<StorySection title="Queue table" note="40px rows, sticky mono headers, sortable columns, hover actions and a briefing detail row. The gallery owns the sample rows.">
		<div class="h-[420px] overflow-hidden rounded-[var(--ds-radius)] border border-border">
			<QueueTable
				columns={queueColumns}
				rows={visiblePrs}
				bind:sort={queueSort}
				selected={selectedRow}
				expanded={expandedRow}
				onSelect={(row: PullRequestData) => (selectedRow = prKey(row))}
				onExpand={(row: PullRequestData) => (expandedRow = expandedRow === prKey(row) ? null : prKey(row))}
				onStar={(row: PullRequestData) => (row.starred = !row.starred)}
				onSort={() => {}}
			>
				{#snippet actions(row: PullRequestData)}
					<button type="button" class={link} aria-haspopup="menu">Snooze…</button>
					<button type="button" class={link} onclick={() => (row.muted = true)}>Mute</button>
				{/snippet}
			</QueueTable>
		</div>
	</StorySection>

	<StorySection title="Overview lanes" note="The lanes, each a band and its rows; an empty lane says so. The waiting lane folds under the actionable ones.">
		<div class="h-[480px] overflow-hidden rounded-[var(--ds-radius)] border border-border">
			<OverviewLanes
				lanes={lanes.map((lane) => (lane.id === 'answer' ? { ...lane, rows: [] } : lane))}
				{waiting}
				{waitingOpen}
				onToggleWaiting={() => (waitingOpen = !waitingOpen)}
				footnote="Status not checked yet for 2 of your PRs."
				summary="4 PRs need you."
			>
				{#snippet actions(row: StoryRow)}
					{#if row.canMerge}<Button variant="primary">Merge</Button>{/if}
					<button type="button" class={link} aria-haspopup="menu">Snooze…</button>
				{/snippet}
			</OverviewLanes>
		</div>
	</StorySection>

	<StorySection title="Filter chips" note="The active filters as removable chips, with Clear all and the shown count.">
		<div class="flex flex-col overflow-hidden rounded-[var(--ds-radius)] border border-border">
			<FilterChips chips={filterChips} shown={6} total={10} onRemove={async () => {}} onClear={async () => {}} />
		</div>
	</StorySection>

	<StorySection title="Pull request header and tabs" note="One 36px line for a PR: state, title, meta, actions. Sections below it carry their counts.">
		<div class="flex flex-col overflow-hidden rounded-[var(--ds-radius)] border border-border">
			<PRHeader pr={prs[1]}>
				{#snippet actions()}
					<Button variant="primary">Merge</Button>
					<Button>Merge when checks succeed</Button>
					<Button>▾</Button>
					<Button pressed={true}>Inspector</Button>
				{/snippet}
			</PRHeader>
			<PRTabs
				items={[
					{ id: 'summary', label: 'Summary' },
					{ id: 'changes', label: 'Changes', count: 52 },
					{ id: 'commits', label: 'Commits', count: 4 },
					{ id: 'checks', label: 'Checks', count: '6/6' },
					{ id: 'guide', label: 'Guide' },
					{ id: 'review', label: 'Review' }
				]}
				bind:value={prTab}
			/>
			<div class="grid h-16 place-items-center font-sans text-[13px] text-muted-foreground">The {prTab} pane.</div>
		</div>
	</StorySection>

	<StorySection title="Inspector" note="Readiness, the actions with why not, people, labels, and the commit metadata.">
		<div class="h-[520px] overflow-hidden rounded-[var(--ds-radius)] border border-border">
			<Inspector
				{readiness}
				checks={prs[1].checks}
				actions={inspectorActions}
				reviewers={[
					{ login: 'rh', verdict: 'approved' },
					{ login: 'ben', verdict: 'pending' }
				]}
				assignees={['rh']}
				labels={[{ name: 'area:goals', color: '1f6feb' }, { name: 'docs' }]}
				milestone="Tauri"
				head={prs[1].head}
				base={prs[1].base}
				updated="{prs[1].age} ago"
				unread={prs[1].unread || 'no'}
				onEdit={() => {}}
				onAction={async () => {}}
			/>
		</div>
	</StorySection>

	<StorySection title="Settings form" note="Two columns of sections on a wide window, one on a narrow one; the caller supplies the fields.">
		<div class="h-[420px] overflow-hidden rounded-[var(--ds-radius)] border border-border">
			<SettingsForm sections={settingsSections}>
				{#snippet children(section: SettingsSection)}
					{#if section.title === 'Connection'}
						<div>
							<TextField layout="row" value="https://git.example.com" label="Forgejo base URL" note="Saved" />
							<TextField layout="row" value="" type="password" label="Forgejo access token" help="Never logged, printed or returned." />
							<CheckboxField layout="row" checked={true} label="Signed in as rh" />
						</div>
					{:else if section.title === 'AI'}
						<div>
							<SelectField layout="row" value="pi's first model" label="Model" options={[{ value: "pi's first model", label: "pi's first model" }, { value: 'qwen', label: 'qwen3.8-flash · rhcr' }]} />
							<SelectField layout="row" value="Lowest" label="Thinking" options={[{ value: 'Off', label: 'Off' }, { value: 'Lowest', label: 'Lowest' }]} />
						</div>
					{:else}
						<div>
							<CheckboxField layout="row" checked={true} label="Show code structure in diffs" error="Not saved: the disk is full" />
							<CheckboxField layout="row" checked={true} label="Show the whole function or class when it’s short" />
						</div>
					{/if}
				{/snippet}
			</SettingsForm>
		</div>
	</StorySection>

	<StorySection title="Sheet, menu, palette and toast" note="The overlays: a modal sheet, an anchored menu with why-not items, a command palette, and a short confirmation.">
		<div class="flex flex-wrap items-center gap-2">
			<Button onclick={() => (sheetOpen = true)}>Open sheet</Button>
			<Button
				onclick={(event: MouseEvent) => {
					menuAnchor = event.currentTarget as HTMLElement;
					menuOpen = true;
				}}>Open menu ▾</Button
			>
			<Button onclick={() => (paletteOpen = true)}>Open palette</Button>
			<Button onclick={() => (toastMessage = toastMessage === 'Link copied' ? '' : 'Link copied')}>Toggle toast</Button>
		</div>
		<Sheet bind:open={sheetOpen} title="Merge" footer={undefined}>
			<p class="m-0 mb-2 font-sans text-[12px] text-muted-foreground">#60 Group sessions 3a · head 6641257 → main</p>
			<div class="grid gap-2">
				<SelectField bind:value={selectValue} label="Merge style" options={[{ value: 'squash', label: 'Squash' }, { value: 'merge', label: 'Merge commit' }, { value: 'rebase', label: 'Rebase' }]} />
				<TextField value="Group sessions 3a: groups run in their own worktree (#60)" label="Commit title" />
				<CheckboxField bind:checked={checkbox} label="Delete branch" />
			</div>
		</Sheet>
		<Menu bind:open={menuOpen} items={menuItems} anchor={menuAnchor} />
		<CommandPalette bind:open={paletteOpen} results={paletteResults} onSelect={() => {}} />
		<Toast message={toastMessage} />
	</StorySection>
	<StorySection title="Stat tile" note="A big number with its label: plain, with a detail line, and linked to the page that lists its items.">
		<div class="grid grid-cols-3 gap-3">
			<StatTile label="Open" value={14} />
			<StatTile label="PRs open" value={5} detail="2 wait on your review" />
			<StatTile label="Needs you" value={3} detail="Open the inbox" href="#inbox" />
		</div>
	</StorySection>

	<StorySection title="Bar chart" note="Issues created and closed per week as bars, PRs merged as a line on the same scale, with a legend; the data is also a table for screen readers. Empty, one week, twelve, and the last two weeks lighter, each saying why in its name.">
		<div class="grid grid-cols-2 gap-6">
			<BarChart label="Throughput, no data" categories={[]} bars={[]} />
			<BarChart label="Throughput, one week" categories={['Week 1']} bars={[{ label: 'Created', values: [3] }]} />
			<BarChart label="Throughput, 12 weeks" categories={weeks} bars={throughputBars} line={throughputMerged} />
			<BarChart label="Throughput, the last weeks lighter" categories={weeks} bars={throughputBars} soft={{ from: 10, label: 'too early to tell' }} />
		</div>
	</StorySection>

	<StorySection title="Donut" note="Open issues as shares of a ring with each word and count; past five slices the rest fold into Other. Empty, one slice (a full ring), by state, and by lane.">
		<div class="grid grid-cols-2 gap-6">
			<Donut label="Open issues, none" slices={[]} />
			<Donut label="Open issues, one state" slices={[{ label: 'Open', count: 6 }]} />
			<Donut label="Open issues by state" slices={stateSlices} />
			<Donut label="Open issues by lane" slices={laneSlices} />
		</div>
	</StorySection>

	<StorySection title="Heatmap" note="Recorded events per day for 26 weeks, Monday first, with the total, the active days and a Less–More scale. Empty, one day, and 182 days.">
		<div class="grid gap-6">
			<Heatmap label="Pulse, no events" days={Array(182).fill(0)} firstWeekday={1} total={0} activeDays={0} />
			<Heatmap label="Pulse, one day" days={[3]} firstWeekday={3} total={3} activeDays={1} />
			<Heatmap
				label="Pulse"
				days={pulseDays}
				firstWeekday={1}
				total={pulseTotal}
				activeDays={pulseActive}
				dayLabel={(i) => `day ${i + 1}`}
			/>
		</div>
	</StorySection>

	<StorySection title="Line chart" note="Issues in scope and done per day as lines on one scale, with a legend; the data is also a table for screen readers. Empty, one day (flat lines), 84 days, and a marked day ahead of the lines' last.">
		<div class="grid grid-cols-3 gap-6">
			<LineChart label="Burnup, no data" categories={[]} series={[]} />
			<LineChart label="Burnup, one day" categories={['Day 1']} series={[{ label: 'Scope', values: [4] }, { label: 'Done', values: [1] }]} />
			<LineChart label="Burnup, 84 days" categories={burnupDays} series={burnupSeries} />
			<LineChart label="Burnup, due in 14 days" categories={[...burnupDays, ...Array.from({ length: 14 }, (_, i) => `Day ${85 + i}`)]} series={burnupSeries} mark={{ index: 97, label: 'Due day 98' }} />
		</div>
	</StorySection>

	<StorySection title="Sparkline" note="A small trend, its summary as its text alternative. Empty, one value (a flat line), and 30 days.">
		<div class="grid grid-cols-3 gap-6">
			<Sparkline label="Issue time to close, no data" values={[]} />
			<Sparkline label="Issue time to close, one day" values={[12]} format={(v) => `${v}h`} />
			<Sparkline label="Issue time to close" values={speedPoints} format={(v) => `${v}h`} />
		</div>
	</StorySection>
</div>

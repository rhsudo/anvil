<script lang="ts">
	// The prototype's screens rebuilt from the components, with the gallery's sample data. Each screen fills the window
	// exactly as it does in Anvil: toolbar, then the pane.
	import {
		AppShell,
		Brand,
		Button,
		EmptyState,
		FilterChips,
		Icon,
		Inspector,
		OverviewLanes,
		PaneTitle,
		PRHeader,
		PRTabs,
		QueueTable,
		SearchField,
		SegmentedControl,
		SelectField,
		SettingsForm,
		Sidebar,
		StatusBar,
		TabStrip,
		TextArea,
		TextField,
		CheckboxField,
		Toolbar,
		prKey,
		type NavGroupData,
		type NavItemData,
		type StatusItemData,
		type SettingsSection,
		type PullRequestData,
		type Tone
	} from '../index.ts';
	import {
		filterChips,
		lanes,
		prs,
		visiblePrs,
		waiting,
		type StoryRow
	} from './data.ts';
	import { link } from '../classes.ts';

	let {
		screen = $bindable('overview')
	}: { screen?: string } = $props();

	const navGroups: NavGroupData[] = [
		{
			caption: 'Review',
			items: [
				{ id: 'overview', label: 'Overview', icon: 'overview' as const, badge: '4', hot: true },
				{ id: 'queue', label: 'Queue', icon: 'queue', badge: '10' }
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

	// The streams behind the status bar: each item lists what is running and jumps to it.
	const openPr = () => ((activeTab = 'pr-60'), (screen = 'pr'));
	const statusItems: StatusItemData[] = [
		{ id: 'health', label: 'server ok', beacon: 'ok' },
		{
			id: 'model',
			label: 'model: review · 1 waiting',
			menu: [
				{ caption: 'Running' },
				{ label: 'Guide · #60 Group sessions 3a', hint: 'qwen3.8-flash', onselect: openPr },
				{ caption: 'Waiting' },
				{ label: 'Brief · #65 Tauri 2', hint: 'next', onselect: openPr }
			]
		},
		{
			id: 'term',
			label: 'terminals 2',
			menu: [
				{ label: 'pi · guide', hint: 'tauri-3-app', onselect: () => (screen = 'local') },
				{ label: 'cargo test', hint: 'main', onselect: () => (screen = 'local') },
				{ separator: true },
				{ label: 'All sessions in Local', onselect: () => (screen = 'local') }
			]
		},
		{
			id: 'attention',
			label: '● 1 session wants you',
			separator: true,
			menu: [{ label: 'pi · guide', why: 'asks to run a command', onselect: () => (screen = 'local') }]
		}
	];

	const prTabs = [
		{ id: 'summary', label: 'Summary' },
		{ id: 'changes', label: 'Changes', count: 52 },
		{ id: 'commits', label: 'Commits', count: 4 },
		{ id: 'checks', label: 'Checks', count: '6/6' },
		{ id: 'guide', label: 'Guide' },
		{ id: 'review', label: 'Review' }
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

	let railCollapsed = $state(false);
	let waitingOpen = $state(false);
	let openTabs = $state([
		{ id: 'pr-66', title: 'Tauri 3: the app', number: 66, status: 'checks' as const },
		{ id: 'pr-60', title: 'Group sessions 3a: groups run in their own worktree', number: 60, status: 'open' as const }
	]);
	let activeTab = $state('pr-60');
	let queueSort = $state<{ key: string; dir: 'asc' | 'desc' }>({ key: 'priority', dir: 'asc' });
	let selectedRow = $state<string | null>('rh/anvil#60');
	let expandedRow = $state<string | null>(null);
	let view = $state('mine');
	let prTab = $state('changes');
	let diffLayout = $state<'unified' | 'split'>('unified');
	let settingsSaved = $state('Saved');

	const pr = $derived(prs.find((p) => p.number === 60)!);
	const readiness = { label: 'Ready to merge', tone: 'ok' as Tone, details: ['Approved by rh.'] };
	const inspectorActions = [
		{ id: 'merge', label: 'Merge', primary: true },
		{ id: 'auto-merge', label: 'Merge when checks succeed' },
		{ id: 'update-merge', label: 'Update branch by merge', why: 'The branch is up to date.' },
		{ id: 'update-rebase', label: 'Update branch by rebase', why: 'The branch is up to date.' },
		{ id: 'convert-draft', label: 'Convert to draft' },
		{ id: 'close', label: 'Close' }
	];

	const settingsSections = [
		{ title: 'Connection', description: 'Where Anvil reads and writes; the token is never shown again.' },
		{ title: 'AI', description: 'Defaults for a new chat. pi runs with its own models.json.' },
		{ title: 'Code intelligence', description: 'Name the function around each change, and offer whole-function views.' }
	];

	function closeTab(id: string) {
		openTabs = openTabs.filter((tab) => tab.id !== id);
		if (!openTabs.length) {
			screen = 'queue';
			return;
		}
		if (activeTab === id) activeTab = openTabs[openTabs.length - 1].id;
	}
</script>

<AppShell>
	{#snippet corner()}
		<Brand compact={railCollapsed} />
	{/snippet}
	{#snippet sidebar()}
		<Sidebar groups={navGroups} {pinned} current={screen} collapsed={railCollapsed} onNavigate={(id: string) => (screen = id)} />
	{/snippet}
	{#snippet tabs()}
		<TabStrip
			tabs={openTabs}
			active={activeTab}
			onSelect={(id: string) => {
				activeTab = id;
				screen = 'pr';
			}}
			onClose={closeTab}
			onNew={() => {}}
			railCollapsed={railCollapsed}
			onToggleRail={() => (railCollapsed = !railCollapsed)}
			onPalette={() => {}}
		/>
	{/snippet}
	{#snippet status()}
		<StatusBar items={statusItems}>
			{#snippet right()}
				<span>4 need you</span>
				<button type="button" class="flex h-full items-center rounded-[var(--ds-radius)] px-1 font-mono text-[11px] hover:bg-muted hover:text-foreground" title="Keyboard shortcuts">?</button>
			{/snippet}
		</StatusBar>
	{/snippet}

	{#if screen === 'overview'}
		<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
			<Toolbar title="Overview" sub="4 PRs need you.">
				<SegmentedControl
					items={[
						{ id: 'merge', label: 'Merge', count: 2 },
						{ id: 'answer', label: 'Answer', count: 2 },
						{ id: 'review', label: 'Review', count: 3 },
						{ id: 'fix', label: 'Fix', count: 2 }
					]}
					value=""
					label="Lanes"
				/>
				<Button><Icon name="refresh" size={12} />Refresh</Button>
			</Toolbar>
			<OverviewLanes
				{lanes}
				{waiting}
				{waitingOpen}
				onToggleWaiting={() => (waitingOpen = !waitingOpen)}
				footnote="Status not checked yet for 0 of your PRs."
				onQueue={() => (screen = 'queue')}
			>
				{#snippet actions(row: StoryRow)}
					{#if row.canMerge}<Button variant="primary">Merge</Button>{/if}
					<button type="button" class={link} aria-haspopup="menu">Snooze…</button>
				{/snippet}
			</OverviewLanes>
		</div>
	{:else if screen === 'queue'}
		<div class="grid min-h-0 grid-rows-[auto_auto_minmax(0,1fr)_auto]">
			<Toolbar title="Queue" sub="Review requested · 6 of 10">
				<SegmentedControl
					items={[
						{ id: 'mine', label: 'Mine' },
						{ id: 'review', label: 'Review requested' },
						{ id: 'ready', label: 'Ready to merge' }
					]}
					bind:value={view}
					label="Saved views"
				/>
				<Button><Icon name="filter" size={12} />Filters <span class="font-mono">3</span></Button>
				<SearchField label="Search the queue" placeholder="Search title, number, author…" width="240px" />
				<SegmentedControl
					items={[
						{ id: 'none', label: 'None' },
						{ id: 'action', label: 'Action' },
						{ id: 'repo', label: 'Repo' }
					]}
					value="none"
					label="Group"
				/>
				<Button>Refresh</Button>
			</Toolbar>
			<FilterChips chips={filterChips} shown={6} total={10} onRemove={() => {}} onClear={() => {}} />
			<QueueTable
				columns={queueColumns}
				rows={visiblePrs}
				bind:sort={queueSort}
				selected={selectedRow}
				expanded={expandedRow}
				onOpen={() => (screen = 'pr')}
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
			{@render fromUi('The briefing bar', 'ui/src/lib/BriefingBar.svelte')}
		</div>
	{:else if screen === 'pr'}
		<div class="grid min-h-0 grid-rows-[auto_auto_minmax(0,1fr)]">
			<PRHeader {pr}>
				{#snippet actions()}
					<Button variant="primary">Merge</Button>
					<Button>Merge when checks succeed</Button>
					<Button>▾</Button>
					<Button pressed={true}>Inspector</Button>
				{/snippet}
			</PRHeader>
			<PRTabs items={prTabs} bind:value={prTab} />
			{#if prTab === 'changes'}
				<div class="grid min-h-0 grid-cols-[minmax(0,1fr)_1px_var(--ds-inspector-w)]">
					<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
						<PaneTitle title="Diff">
							<SegmentedControl
								items={[
									{ id: 'unified', label: 'Unified' },
									{ id: 'split', label: 'Split' }
								]}
								bind:value={diffLayout}
								label="Layout"
							/>
						</PaneTitle>
						{@render fromUi('The file tree and the diff', 'ui/src/lib/FileTree.svelte, ChangesDiff.svelte')}
					</div>
					<div class="bg-border"></div>
					<Inspector
						{readiness}
						checks={pr.checks}
						actions={inspectorActions}
						reviewers={[{ login: 'rh', verdict: 'approved' }]}
						assignees={['rh']}
						labels={[{ name: 'area:goals', color: '1f6feb' }]}
						milestone="Tauri"
						head={pr.head}
						base={pr.base}
						updated="{pr.age} ago"
						unread={pr.unread || 'no'}
						onEdit={() => {}}
						onAction={() => {}}
					/>
				</div>
			{:else if prTab === 'checks'}
				{@render fromUi('The checks and their logs', 'ui/src/lib/ChecksTab.svelte')}
			{:else}
				<div class="min-h-0 overflow-y-auto px-6 py-4">
					<div class="flex items-center gap-2.5">
						<span class="font-mono text-[12px] text-muted-foreground">rh opened this pull request · 27 m ago</span>
						<span class="font-mono text-[12px] text-muted-foreground">21 files</span>
						<span class="font-mono text-[12px] text-muted-foreground">+1184 −209</span>
						<span class="font-mono text-[12px] text-muted-foreground">4 commits</span>
					</div>
					<div class="mt-3 grid gap-6 min-[1180px]:grid-cols-[minmax(0,1fr)_210px]">
						<div class="max-w-[78ch] font-sans text-[16px] leading-[1.62] text-foreground/85">
							<p class="m-0">
								Group 3 of the Tauri goal: the desktop app. The scaffold in <code class="rounded-[var(--ds-radius)] bg-muted px-1 font-mono text-[.87em]">app/</code> becomes a shell that runs
								the server in-process and loads <code class="rounded-[var(--ds-radius)] bg-muted px-1 font-mono text-[.87em]">ui/</code> in its window.
							</p>
							<h2 class="mt-[1.6em] mb-[.5em] text-[1.25em] font-semibold leading-[1.25] text-foreground">What now works</h2>
							<ul class="my-[.6em] list-disc pl-5">
								<li class="my-[.28em]"><code class="rounded-[var(--ds-radius)] bg-muted px-1 font-mono text-[.87em]">npx tauri dev</code> opens Anvil in a window.</li>
								<li class="my-[.28em]">The page uses IPC automatically; a browser tab keeps HTTP.</li>
								<li class="my-[.28em]">An aborted signal calls <code class="rounded-[var(--ds-radius)] bg-muted px-1 font-mono text-[.87em]">rpc_cancel</code>.</li>
							</ul>
						</div>
						<div>
							<div class="flex h-[26px] items-center border-b border-[var(--ds-line)] bg-background px-2.5 font-mono text-[10px] font-medium uppercase tracking-[.07em] text-muted-foreground">Threads</div>
							<div class="grid gap-1 py-2">
								<button type="button" class="text-left font-mono text-[12px] text-muted-foreground hover:text-foreground">ui/src/lib/ipc.ts:24</button>
								<button type="button" class="text-left font-mono text-[12px] text-muted-foreground hover:text-foreground">app/src-tauri/src/rpc.rs:41</button>
							</div>
						</div>
					</div>
				</div>
			{/if}
		</div>
	{:else if screen === 'local'}
		<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
			<Toolbar title="Local" sub="2 repositories · 2 sessions">
				<SearchField label="Add a repository" placeholder="/path/to/a/checkout or ~/…" width="260px" />
				<Button>Choose folder…</Button>
				<Button variant="primary">Add</Button>
				<Button>Fetch and refresh</Button>
			</Toolbar>
			<div class="grid min-h-0 grid-cols-[minmax(0,1fr)_1px_320px]">
				<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
					<PaneTitle title="Repositories" count={2} />
					<div class="min-h-0 overflow-y-auto">
						{#each [{ name: 'anvil', path: '/Users/me/workspace/anvil', branches: [['main', 'checkout', 0]] }, { name: 'anvil-tauri-3', path: '/Users/me/workspace/anvil-tauri-3', branches: [['tauri-3-app', 'worktree · anvil-tauri-3', 3], ['crate-structure', 'worktree · anvil', 26]] }] as repo (repo.name)}
							<div class="flex h-8 items-center gap-2.5 border-y border-border bg-[var(--ds-panel)] px-3">
								<span class="font-sans text-[13px]">{repo.name}</span>
								<span class="min-w-0 truncate font-mono text-[12px] text-muted-foreground">{repo.path}</span>
								<span class="ml-auto flex gap-0.5">
									<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground">New issue</button>
									<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground">New session</button>
								</span>
							</div>
							{#each repo.branches as branch (branch[0])}
								<div class="flex h-[var(--ds-row-h)] items-center gap-2.5 border-b border-[var(--ds-line)] pl-6 pr-3">
									<span class="font-mono text-[12px]">{branch[0]}</span>
									<span class="min-w-0 truncate font-sans text-[12px] text-muted-foreground">{branch[1]}</span>
									<span class="ml-auto font-mono text-[12px] text-muted-foreground">{branch[2]} h ago</span>
								</div>
							{/each}
						{/each}
					</div>
				</div>
				<div class="bg-border"></div>
				<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
					<PaneTitle title="Terminal sessions" count={2} />
					<div class="min-h-0 overflow-y-auto">
						{#each [{ label: 'pi · guide', where: 'tauri-3-app · anvil-tauri-3', attention: true }, { label: 'cargo test', where: 'main · anvil', attention: false }] as session (session.label)}
							<div class="flex min-h-[var(--ds-row-h)] items-center gap-2 border-b border-[var(--ds-line)] px-3 py-1.5">
								<i class="block size-[7px] rounded-full {session.attention ? 'bg-[var(--ds-warning)]' : 'bg-[var(--ds-success)]'}"></i>
								<div class="min-w-0 flex-1">
									<div class="truncate font-mono text-[12px]">{session.label}</div>
									<div class="truncate font-sans text-[12px] text-muted-foreground">{session.where}</div>
								</div>
								<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground">Open</button>
								<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground">Stop</button>
							</div>
						{/each}
					</div>
				</div>
			</div>
		</div>
	{:else if screen === 'goals'}
		<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
			<Toolbar title="Goals" sub="issue → goal → groups → pull requests">
				<Button>New from an issue</Button>
			</Toolbar>
			<div class="min-h-0 overflow-y-auto">
				<EmptyState title="No goals yet" text="A goal starts from a saved issue: the interview, the fact sheet you accept, the plan you approve, then one group per pull request.">
					<Button variant="primary">Open Local › Issues</Button>
				</EmptyState>
			</div>
		</div>
	{:else if screen === 'chat'}
		<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
			<Toolbar title="Chat">
				<SelectField value="qwen3.8-flash" ariaLabel="Model" options={[{ value: 'qwen3.8-flash', label: 'qwen3.8-flash · rhcr' }, { value: 'claude', label: 'claude-sonnet · anthropic' }]} />
				<SelectField value="off" ariaLabel="Thinking" options={[{ value: 'off', label: 'off' }, { value: 'lowest', label: 'lowest' }, { value: 'medium', label: 'medium' }]} />
				<Button>New chat</Button>
			</Toolbar>
			{@render fromUi('The chat', 'ui/src/lib/ChatView.svelte')}
		</div>
	{:else if screen === 'settings'}
		<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
			<Toolbar title="Settings" sub={settingsSaved}>
				<Button variant="primary">Save</Button>
			</Toolbar>
			<SettingsForm sections={settingsSections}>
				{#snippet children(section: SettingsSection)}
					{#if section.title === 'Connection'}
						<div>
							<TextField layout="row" value="https://git.example.com" label="Forgejo base URL" />
							<TextField layout="row" value="" type="password" label="Forgejo access token" help="Never logged, printed or returned." />
							<TextArea layout="row" value="rh/anvil" rows={2} label="Watched repositories" help="owner/name, one per line." />
							<CheckboxField layout="row" checked={true} label="Signed in as rh" />
						</div>
					{:else if section.title === 'AI'}
						<div>
							<SelectField layout="row" value="pi's first model" label="Model" options={[{ value: "pi's first model", label: "pi's first model" }, { value: 'qwen', label: 'qwen3.8-flash · rhcr' }]} />
							<SelectField layout="row" value="Lowest" label="Thinking" options={[{ value: 'Off', label: 'Off' }, { value: 'Lowest', label: 'Lowest' }]} />
							<TextField layout="row" value="1" type="number" label="Calls at once per model" help="Different models run side by side." />
						</div>
					{:else}
						<div>
							<CheckboxField layout="row" checked={true} label="Show code structure in diffs" />
							<CheckboxField layout="row" checked={true} label="Show the whole function or class when it’s short" />
						</div>
					{/if}
				{/snippet}
			</SettingsForm>
		</div>
	{:else}
		<div class="grid min-h-0 place-items-center">
			<EmptyState title="Nothing here" text="Pick a screen in the sidebar." />
		</div>
	{/if}
</AppShell>

<!-- A view that stays in ui/ and only takes the theme: the screen shows where it goes, not a second copy of it. -->
{#snippet fromUi(what: string, file: string)}
	<div class="grid place-items-center border border-dashed border-border bg-[var(--ds-panel)] p-3 text-center">
		<div class="grid gap-1">
			<p class="m-0 font-sans text-[13px] text-foreground">{what} from <code class="font-mono text-[12px]">ui/</code>, with the theme</p>
			<p class="m-0 font-mono text-[11px] text-muted-foreground">{file}</p>
		</div>
	</div>
{/snippet}

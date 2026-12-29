<script lang="ts">
	// The phone's domain: every control with its states at phone width, then the prototype the reader approved, in a frame
	// of its own so its page styles stay its own.
	import {
		BarChart,
		Donut,
		Heatmap,
		Icon,
		LineChart,
		PhoneCard,
		PhoneChart,
		PhoneComposer,
		PhonePager,
		PhoneRow,
		PhoneSections,
		PhoneSelect,
		PhoneSheet,
		PhoneSwitch,
		PhoneTabBar,
		PhoneTextField,
		PhoneToast,
		PhoneTopBar,
		Sparkline,
		chartTable,
		chartWords,
		dayWords,
		link,
		pairsTable,
		phone,
		sliceWords,
		type PhonePageData,
		type PhoneSectionData,
		type PhoneTabData
	} from '../index.ts';
	import StorySection from './StorySection.svelte';

	/** Phone width, as the approved prototype was drawn at. */
	const screen = 'w-[393px] max-w-full overflow-hidden border border-border bg-background';

	const tabs = (count: number): PhoneTabData[] => [
		{ id: 'inbox', label: 'Inbox', icon: 'inbox', href: '#inbox', count },
		{ id: 'work', label: 'Work', icon: 'target', href: '#work' },
		{ id: 'review', label: 'Review', icon: 'pull-request', href: '#review' },
		{ id: 'sessions', label: 'Sessions', icon: 'terminal', href: '#sessions' },
		{ id: 'more', label: 'More', icon: 'menu', href: '#more' }
	];
	const few: PhoneSectionData[] = [
		{ id: 'issues', label: 'Issues', href: '#issues', count: 5 },
		{ id: 'goals', label: 'Goals', href: '#goals', count: 1 },
		{ id: 'queue', label: 'Queue', href: '#queue', count: 3 }
	];
	const many: PhoneSectionData[] = [
		{ id: 'summary', label: 'Summary', href: '#summary' },
		{ id: 'changes', label: 'Changes', href: '#changes', count: 3 },
		{ id: 'commits', label: 'Commits', href: '#commits', count: 2 },
		{ id: 'checks', label: 'Checks', href: '#checks', count: '1/3' },
		{ id: 'guide', label: 'Guide', href: '#guide', dot: 'ready' },
		{ id: 'findings', label: 'AI review', href: '#findings', count: 1 }
	];
	const agents = ['Claude Code', 'pi'].map((name) => ({ value: name, label: name }));

	const columns = [
		{ id: 'inbox', label: 'Inbox', count: 24 },
		{ id: 'shaping', label: 'Shaping', count: 1 },
		{ id: 'building', label: 'Building', count: 2 },
		{ id: 'review', label: 'In review', count: 0 }
	];
	const weekNames = Array.from({ length: 12 }, (_, i) => `Week ${i + 1}`);
	const throughput = [
		{ label: 'Created', values: [3, 5, 2, 8, 6, 4, 7, 9, 5, 3, 6, 4] },
		{ label: 'Closed', values: [1, 4, 3, 6, 7, 2, 5, 8, 6, 4, 5, 3] }
	];
	const shares = [
		{ label: 'Open', count: 14 },
		{ label: 'In progress', count: 3 },
		{ label: 'Parked', count: 6 }
	];
	const year = Array.from({ length: 371 }, (_, i) => ((i * 7) % 11) % 5);
	const speeds = [4, 6, 3, 8, 5, 9, 2, 7];
	let week = $state<number>();
	let slice = $state<number>();
	let heatDay = $state<number>();
	let speed = $state<number>();
	let column = $state('shaping');
	let sheetOpen = $state(false);
	let rowsOpen = $state(false);
	let agent = $state('Claude Code');
	let title = $state('Skip what Git ignores');
	let note = $state('');
	let ready = $state(true);
	let merge = $state(false);
	let draft = $state('');
	let long = $state('It grows with its text, a line at a time, so you can read all of what you wrote.\n\nAfter about six lines it stops growing, and scrolls.');
	let message = $state<string>();
	let timer: ReturnType<typeof setTimeout> | undefined;
	function say(text: string) {
		message = text;
		clearTimeout(timer);
		timer = setTimeout(() => (message = undefined), 2200);
	}
</script>

<StorySection title="PhoneTopBar" note="On a tab's own page, and on a page opened from one: Back, a line under the title, and buttons. A long title is cut, never wrapped.">
	<div class="flex flex-col gap-4">
		<div class={screen}>
			<PhoneTopBar title="Inbox">
				{#snippet actions()}
					<button class={phone.iconBtn} aria-label="Search"><Icon name="search" size={22} /></button>
					<button class={phone.iconBtn} aria-label="New"><Icon name="plus" size={22} /></button>
				{/snippet}
			</PhoneTopBar>
		</div>
		<div class={screen}>
			<PhoneTopBar title="Folders search should skip, when a repository has its packages installed" sub="field-notes · work session" back="#inbox">
				{#snippet actions()}
					<button class={phone.iconBtn} aria-label="More actions"><Icon name="more" size={22} /></button>
					<button class={phone.iconBtn} aria-label="Next" disabled><Icon name="chevron-right" size={22} /></button>
				{/snippet}
			</PhoneTopBar>
		</div>
	</div>
</StorySection>

<StorySection title="PhoneTabBar" note="Five tabs. The count says how many things wait; at 0 there is none, and past 99 it says 99+.">
	<div class="flex flex-col gap-4">
		<div class={screen}><PhoneTabBar tabs={tabs(3)} current="inbox" /></div>
		<div class={screen}><PhoneTabBar tabs={tabs(120)} current="work" /></div>
		<div class={screen}><PhoneTabBar tabs={tabs(0)} current="more" /></div>
	</div>
</StorySection>

<StorySection title="PhoneSections" note="The section bar. It scrolls sideways when its sections don't fit, and keeps the current one in view.">
	<div class="flex flex-col gap-4">
		<div class={screen}><PhoneSections sections={few} current="issues" label="Work" /></div>
		<div class={screen}><PhoneSections sections={many} current="findings" label="Pull request" /></div>
	</div>
</StorySection>

<StorySection title="PhonePager" note="Pages side by side, each a screen wide and scrolling by itself. A swipe settles on the next one; a tap on a name goes to it.">
	<div class="{screen} h-[420px]">
		<PhonePager label="Columns" pages={columns} bind:current={column}>
			{#snippet children(page: PhonePageData)}
				{#each Array.from({ length: page.count ?? 0 }, (_, i) => i + 1) as n (n)}<PhoneRow title="{page.label}, issue {n}" sub="NOTE-{n} · Work" href="#issue" />{:else}<p class="p-4 text-[15px] text-muted-foreground">Nothing here.</p>{/each}
			{/snippet}
		</PhonePager>
	</div>
</StorySection>

<StorySection title="PhoneRow" note="A link, a button or plain; two lines or one; with an icon or a state's dot, and room at the end.">
	<div class={screen}>
		<PhoneRow title="Merged: Sort notes by last edit" sub="PR #40 · 2 h" icon="check" href="#merged" />
		<PhoneRow title="A title that needs more room than one line takes a second, and is cut after that however long it goes on for" sub="NOTE-34 · Bug" href="#long">
			{#snippet right()}<span class={phone.tag('ok')}>ready</span>{/snippet}
		</PhoneRow>
		<PhoneRow title="Search across repositories" sub="Claude Code · field-notes" dot="warn" href="#session">
			{#snippet right()}<span class="text-[13px] text-[var(--ds-warning)]">wants you</span>{/snippet}
		</PhoneRow>
		<PhoneRow title="Settings" one icon="settings" href="#settings" />
		<PhoneRow title="Close issue" one tone="danger" onclick={() => say('Issue closed')} />
		<PhoneRow title="Group 1’s AI review" sub="pi · 3 min" one dot="warn">
			{#snippet right()}<button class={phone.btn('default', true)} onclick={() => say('Stopped')}>Stop</button>{/snippet}
		</PhoneRow>
	</div>
</StorySection>

<StorySection title="PhoneCard" note="A box for one thing. Its edge is amber when it waits for you. With the tags, and the buttons: main, plain, one that takes something away, and disabled.">
	<div class="{screen} grid gap-3 p-4">
		<PhoneCard ask>
			<p class="font-semibold">Group 2’s plan needs you</p>
			<p class="mb-3 mt-1 text-[13px] text-muted-foreground">It changes a fact you accepted.</p>
			<button class="{phone.btn('primary')} w-full">Read the plan</button>
		</PhoneCard>
		<PhoneCard>
			<div class="mb-3 flex flex-wrap gap-2">
				<span class={phone.tag('ok')}>ready</span>
				<span class={phone.tag('warn')}>waits on you</span>
				<span class={phone.tag('danger')}>checks failed</span>
				<span class={phone.tag('info')}>merged</span>
				<span class={phone.tag()}>not started</span>
			</div>
			<div class={phone.btns}>
				<button class={phone.btn()}>Look</button>
				<button class={phone.btn('danger')}>Remove</button>
				<button class={phone.btn('primary')} disabled>Merge</button>
			</div>
		</PhoneCard>
	</div>
</StorySection>

<StorySection title="PhoneSheet" note="From the bottom of the screen. Its Close button, a tap beside it and Escape close it. A menu's rows run edge to edge.">
	<div class="{screen} {phone.btns} p-4">
		<button class={phone.btn()} onclick={() => (sheetOpen = true)}>A question</button>
		<button class={phone.btn()} onclick={() => (rowsOpen = true)}>A menu</button>
	</div>
	<PhoneSheet bind:open={sheetOpen} title="Approve this plan?">
		<div class="grid gap-3">
			<p>Group 2 starts building.</p>
			<button class={phone.btn('primary')} onclick={() => { sheetOpen = false; say('Approved'); }}>Approve and start</button>
		</div>
	</PhoneSheet>
	<PhoneSheet bind:open={rowsOpen} title="Issue" flush>
		{#each ['Comment', 'Change lane or priority', 'Mark ready'] as action (action)}
			<PhoneRow title={action} one onclick={() => { rowsOpen = false; say(action); }} />
		{/each}
		<PhoneRow title="Close issue" one tone="danger" onclick={() => { rowsOpen = false; say('Issue closed'); }} />
	</PhoneSheet>
</StorySection>

<StorySection title="PhoneSelect" note="A choice. A tap opens the phone's own picker.">
	<div class="{screen} {phone.fields}">
		<PhoneSelect label="Agent" bind:value={agent} options={agents} />
		<PhoneSelect label="Lane" help="Where it shows on the board." value="a" options={[{ value: 'a', label: 'A lane with a long name' }, { value: 'b', label: 'Export' }]} />
		<PhoneSelect label="Thinking" note="Saved" value="low" options={[{ value: 'low', label: 'low' }]} />
		<PhoneSelect label="Reviewer" error="Not saved: try again." value="pi" options={[{ value: 'pi', label: 'pi' }]} />
		<PhoneSelect label="Model" disabled value="x" options={[{ value: 'x', label: 'Same as AI' }]} />
	</div>
</StorySection>

<StorySection title="PhoneTextField" note="One line, or a few. Its text is 16 px, so an iPhone doesn't zoom the page.">
	<div class="{screen} {phone.fields}">
		<PhoneTextField label="Title" bind:value={title} />
		<PhoneTextField label="Note" help="Goes with your answer." placeholder="Say what you saw" multiline bind:value={note} />
		<PhoneTextField label="Port" inputmode="numeric" value="80800" error="A port is at most 65535." />
		<PhoneTextField label="Command" literal note="Saved" value="claude --verbose" />
		<PhoneTextField label="Branch" value="main" disabled />
		<PhoneTextField label="Base branch" literal suggestions={['main', 'release']} value="main" />
	</div>
</StorySection>

<StorySection title="PhoneSwitch" note="A tap anywhere on the row switches it.">
	<div class="{screen} {phone.fields}">
		<PhoneSwitch label="Ready for work" help="It can be queued." bind:checked={ready} />
		<PhoneSwitch label="Merge when ready" bind:checked={merge} />
		<PhoneSwitch label="Rust" note="Saving…" checked />
		<PhoneSwitch label="Python" error="Not saved: try again." />
		<PhoneSwitch label="Always sync" help="Needs a remote." disabled />
	</div>
</StorySection>

<StorySection title="PhoneChart" note="Each chart with a tap or the arrow keys choosing a point: its numbers in words under it, and all of them in a table. The year of days goes on below when it doesn't fit. Nothing yet.">
	<div class="flex flex-col gap-4">
		{#each [{ title: 'Throughput', words: week === undefined ? undefined : chartWords(weekNames, throughput, week), table: chartTable(weekNames, throughput) }] as c (c.title)}
			<div class={screen}><PhoneChart {...c}><BarChart label={c.title} categories={weekNames} bars={throughput} chosen={week} onchoose={(i: number) => (week = i)} /></PhoneChart></div>
			<div class={screen}><PhoneChart {...c} title="Burnup"><LineChart label="Burnup" categories={weekNames} series={throughput} chosen={week} onchoose={(i: number) => (week = i)} /></PhoneChart></div>
		{/each}
		<div class={screen}>
			<PhoneChart title="Breakdown" words={slice === undefined ? undefined : sliceWords(shares, slice)} table={pairsTable(['', 'Count'], shares.map((s) => s.label), shares.map((s) => s.count))}>
				<Donut label="Open issues by state" slices={shares} chosen={slice} onchoose={(i: number) => (slice = i)} />
			</PhoneChart>
		</div>
		<div class={screen}>
			<PhoneChart title="Pulse" words={heatDay === undefined ? undefined : dayWords(year[heatDay], `day ${heatDay + 1}`)} table={pairsTable(['', 'Events'], year.map((_, i) => `day ${i + 1}`), year)}>
				<Heatmap label="Recorded events per day" days={year} firstWeekday={1} total={742} activeDays={318} wrap={27} chosen={heatDay} onchoose={(i: number) => (heatDay = i)} />
			</PhoneChart>
		</div>
		<div class={screen}>
			<PhoneChart title="Speed" words={speed === undefined ? undefined : `day ${speed + 1} · ${speeds[speed]}h`} table={pairsTable(['', 'Median'], speeds.map((_, i) => `day ${i + 1}`), speeds.map((v) => `${v}h`))}>
				<Sparkline label="Issue time to close" values={speeds} format={(v: number) => `${v}h`} pointLabel={(i: number) => `day ${i + 1}`} chosen={speed} onchoose={(i: number) => (speed = i)} />
			</PhoneChart>
		</div>
		<div class={screen}><PhoneChart title="Nothing yet" table={{ head: [], rows: [] }}><BarChart label="No data" categories={[]} bars={[]} onchoose={() => {}} /></PhoneChart></div>
	</div>
</StorySection>

<StorySection title="PhoneComposer" note="The message box: empty, with a long text, on its way, held back by the page, and inside a page that scrolls.">
	<div class="flex flex-col gap-4">
		<div class={screen}><PhoneComposer label="Write a reply" bind:value={draft} onsend={() => { draft = ''; say('Sent'); }} /></div>
		<div class={screen}><PhoneComposer label="Write a reply" bind:value={long} onsend={() => say('Sent')} /></div>
		<div class={screen}><PhoneComposer label="Write a reply" value="On its way" sending onsend={() => {}} /></div>
		<div class={screen}><PhoneComposer label="Write a message" value="No repository picked yet" blocked onsend={() => {}} /></div>
		<div class={screen}><PhoneComposer label="Write a comment" inline onsend={() => {}} /></div>
	</div>
</StorySection>

<StorySection title="PhoneToast" note="A short message under the top bar, for about two seconds. The page that shows it takes it away.">
	<div class="{screen} p-4"><button class="{phone.btn()} w-full" onclick={() => say('Sent to the work session')}>Show one</button></div>
	<PhoneToast {message} />
</StorySection>

<StorySection title="Prototype" note="Every page at phone size, with made-up data. For trying out ideas; mobile-prototype/README.md says where later decisions differ.">
	<a class={link} href="/mobile-prototype/index.html" target="_blank">Open it by itself</a>
	<iframe class="h-[940px] w-full border-0" src="/mobile-prototype/index.html" title="Anvil on a phone, prototype"></iframe>
</StorySection>

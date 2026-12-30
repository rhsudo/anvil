/** The tones a status word or badge can carry. Each carries a word or a glyph, never colour alone. */
export type Tone =
	| 'open'
	| 'draft'
	| 'merged'
	| 'closed'
	| 'warn'
	| 'danger'
	| 'info'
	| 'ok'
	| 'review'
	| 'muted';

export type ButtonVariant = 'default' | 'primary' | 'secondary' | 'ghost' | 'danger';
export type ControlSize = 'sm' | 'md';

export type IconName =
	| 'archive'
	| 'overview'
	| 'queue'
	| 'folder'
	| 'target'
	| 'chat'
	| 'settings'
	| 'plus'
	| 'search'
	| 'filter'
	| 'refresh'
	| 'close'
	| 'chevron-down'
	| 'chevron-left'
	| 'chevron-right'
	| 'inbox'
	| 'menu'
	| 'more'
	| 'pull-request'
	| 'external'
	| 'star'
	| 'pin'
	| 'check'
	| 'x'
	| 'comment'
	| 'file'
	| 'terminal'
	| 'branch'
	| 'alert'
	| 'info'
	| 'panel'
	| 'command'
	| 'sun'
	| 'moon'
	| 'monitor'
	| 'copy'
	| 'trash'
	| 'play'
	| 'stop'
	| 'arrow-up'
	| 'arrow-down'
	| 'clock'
	| 'edit'
	| 'flask'
	| 'split-right'
	| 'split-down'
	| 'maximize'
	| 'minimize';

export interface NavItemData {
	id: string;
	label: string;
	/** A link to its screen: the item renders <a href>, so the router, middle-click and links' roles work. */
	href?: string;
	icon: IconName;
	badge?: string;
	/** A badge that needs attention fills with the primary ink. */
	hot?: boolean;
	title?: string;
}

export interface NavGroupData {
	/** The group's heading; empty for the leading group, which shows none. */
	caption: string;
	items: NavItemData[];
}

export interface TabData {
	id: string;
	title: string;
	/** A PR's number, shown after its title. */
	number?: number;
	/** What the tab's dot says: the PR's state, running checks, AI work running, work finished there, or a session
	 * wanting you. None: no dot. */
	status?: 'open' | 'draft' | 'merged' | 'closed' | 'checks' | 'running' | 'ready' | 'attention';
	selected?: boolean;
	/** Stays on its page; shown compact on the left, with no close control until unpinned. */
	pinned?: boolean;
}

export interface StatusItemData {
	id: string;
	label: string;
	/** A leading beacon for server health. */
	beacon?: 'ok' | 'down' | 'busy';
	title?: string;
	onclick?: () => void;
	hidden?: boolean;
	/** A hairline before this item, to group what follows. */
	separator?: boolean;
	/** The streams behind this item (runs, sessions): it opens a menu to jump to one. */
	menu?: MenuItemData[];
	/** A test id for the item's element. */
	testid?: string;
}

export interface ReviewState {
	label: string;
	tone: Tone;
	details?: string[];
}

export interface ChecksState {
	passed: number;
	total: number;
	failed?: number;
	running?: boolean;
}

export interface BriefingState {
	status: 'none' | 'queued' | 'generating' | 'ready' | 'stale' | 'failed';
	summary?: string;
	error?: string;
	stale?: boolean;
	systems?: string[];
	priorities?: string[];
	/** The model that wrote it. */
	model?: string;
}

/** A field the inspector edits through a picker. */
export type InspectorField = 'reviewers' | 'assignees' | 'labels' | 'milestone';

/** One of a PR's actions; `why` says why it cannot run now. */
export interface InspectorAction {
	id: string;
	label: string;
	why?: string;
	/** The one action that matters most (Merge): drawn as the primary button. */
	primary?: boolean;
}

export interface InspectorPerson {
	login: string;
	verdict: 'approved' | 'changes-requested' | 'commented' | 'dismissed' | 'pending';
}

/** A label with its colour, as Forgejo sends it (hex, no #). */
export interface InspectorLabel {
	name: string;
	color?: string;
}

/** What a pull request's header shows; a queue row (`PullRequestData`) carries all of it. */
export interface PrHeadData {
	number: number;
	title: string;
	repo: string;
	author: string;
	state: 'open' | 'draft' | 'merged' | 'closed';
	draft?: boolean;
	add: number;
	del: number;
	files?: number;
}

/** One of a pull request's sections. With `href`, the sections are links (the router, a middle-click, a reload). */
export interface PrTab {
	id: string;
	label: string;
	count?: string | number;
	href?: string;
	/** A dot after the label: something is ready there, or running. */
	dot?: 'ready' | 'running';
}

/** A pull request as the queue and overview render it. */
export interface PullRequestData {
	/** Where the title opens: the PR in the app. */
	href?: string;
	/** The PR on Forgejo; queue rows carry it as `data-url`. */
	url?: string;
	number: number;
	title: string;
	repo: string;
	author: string;
	role: string;
	state: 'open' | 'draft' | 'merged' | 'closed';
	draft?: boolean;
	checks?: ChecksState;
	review: ReviewState;
	add: number;
	del: number;
	/** Changed files; the queue does not know it. */
	files?: number;
	age: string;
	ageMinutes?: number;
	unread?: string;
	starred?: boolean;
	labels?: string[];
	conflict?: boolean;
	/** Why a snoozed PR came back ("Back: new commits"), until read. */
	backLine?: string;
	lane?: string;
	/** Past its lane's threshold: the server decides, the row only shows it. */
	stale?: boolean;
	muted?: boolean;
	snoozed?: boolean;
	briefing?: BriefingState;
	head?: string;
	base?: string;
	commits?: number;
}

/** One Overview row, in the server's words: the components only render them. */
export interface OverviewRowData {
	/** Stable while the row stays in its lane. */
	key: string;
	/** The PR on Forgejo; rows carry it as `data-url`. */
	url: string;
	/** Where the title opens: the PR in the app. */
	href: string;
	/** The PR's title, or the row's own ("main is failing after #2 merged"). */
	title: string;
	number: number;
	repo: string;
	/** Who the row is about (the author to review, the reviewer to answer); never the reader. */
	person?: string;
	/** Why it is in the lane, minus what the lane already says. */
	reasons: { label: string; tone: Tone }[];
	/** Merge rows: approved, behind and the like. */
	notes?: string[];
	/** Where the fix starts when it is not the PR (the failing job). */
	link?: string;
	/** The row in words, for screen readers. */
	description?: string;
	/** How long it has waited ("2 d"), and what that measures. */
	waiting: string;
	waitingTitle?: string;
	/** Past the lane's threshold. */
	stale?: { label: string; title: string };
}

/** A queue column: `id` picks how its cells render. */
export interface QueueColumn {
	id: string;
	label: string;
	/** A column that sorts by this key shows its arrow when it is the active one. */
	sortKey?: string;
	width?: string;
	align?: 'left' | 'right';
}

export interface QueueGroup<Row> {
	label: string;
	/** The group's size as the server counts it; the rows shown when absent. */
	count?: number;
	rows: Row[];
}

export interface LaneData<Row extends OverviewRowData = OverviewRowData> {
	id: string;
	label: string;
	/** The lane's word in the count strip. */
	short: string;
	empty: string;
	/** What the rows share ("16 checks failed"). */
	summary?: string;
	rows: Row[];
	/** Merge only: mergeable rows set aside (not approved, or idle); not counted as work. */
	parked?: Row[];
}

export interface FilterChipData {
	key: string;
	label: string;
	/** Shown after the label; a chip whose label says it all has none. */
	value?: string;
}

export interface MenuItemData {
	label?: string;
	hint?: string;
	why?: string;
	disabled?: boolean;
	separator?: boolean;
	caption?: string;
	/** A destination: the item is a link, so the router and middle-click work. */
	href?: string;
	/** A choice that calls Anvil returns its promise: the menu shows it working. */
	onselect?: () => unknown;
}

export interface PaletteResultData {
	id: string;
	label: string;
	group: string;
	icon?: IconName;
}

/** One of the phone's tabs. */
export interface PhoneTabData {
	id: string;
	label: string;
	icon: IconName;
	href: string;
	/** How many things wait there; none at 0. */
	count?: number;
}

/** One page of a PhonePager. */
export interface PhonePageData {
	id: string;
	label: string;
	count?: number;
}

/** One of a phone page's sections. */
export interface PhoneSectionData {
	id: string;
	label: string;
	href: string;
	count?: string | number;
	/** A mark after the label: its work runs, or is ready to read. */
	dot?: 'ready' | 'running';
}

/** A section of the settings form: a caption and an optional sentence under it. */
export interface SettingsSection {
	title: string;
	description?: string;
}

/** One named chart series: a value per category. */
export interface ChartSeries {
	label: string;
	values: number[];
}

/** A labelled line across a chart at one category. */
export interface ChartMark {
	index: number;
	label: string;
}

/** The categories from one on that are drawn lighter, and why: "too early to tell". */
export interface ChartSoft {
	from: number;
	label: string;
}

/** One named share of a whole (a donut slice). */
export interface ChartSlice {
	label: string;
	count: number;
}

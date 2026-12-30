// Source checks over packages/web/src, ported from the donor's tests/tailwind-has.test.ts and tests/banned-icons.test.ts.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import type { RouteId } from '$app/types';
import { callers } from './pressed.ts';
import { phonePage, PR_TABS } from './shell/pages.ts';

const root = join(import.meta.dirname, '..');
const sources = (readdirSync(root, { recursive: true }) as string[])
	.filter((p) => /\.(svelte|ts|css)$/.test(p) && !p.startsWith('client/') && !p.endsWith('.test.ts'))
	.map((p) => ({ path: p, text: readFileSync(join(root, p), 'utf8') }));

void test('no :has() variants (group-has, peer-has, in-has): they restyle the whole page on every change', () => {
	const hits = sources.filter((s) => /\b(group|peer|in)-has-/.test(s.text)).map((s) => s.path);
	assert.deepEqual(hits, []);
});

void test('no sparkles icon on AI actions', () => {
	const hits = sources.filter((s) => /sparkle/i.test(s.text)).map((s) => s.path);
	assert.deepEqual(hits, []);
});

void test('the scan sees the UI', () => {
	assert.ok(sources.some((s) => s.path.endsWith('GuideTab.svelte')));
});

void test('every non-Pair AI surface reads the mode store, so Pair and Quiet modes hide it', () => {
	const surfaces = [
		'lib/pr/tabs.svelte.ts',
		'lib/pr/Desktop.svelte',
		'lib/local-review/Desktop.svelte',
		'lib/DraftView.svelte',
		'lib/PhoneDraft.svelte',
		'lib/review-list/state.svelte.ts',
		'lib/review-list/Desktop.svelte',
		'lib/review-list/Phone.svelte',
		'lib/overview-page/state.svelte.ts',
		'lib/overview-page/briefing.svelte.ts',
		'lib/overview-page/Desktop.svelte',
		'lib/overview-page/PhoneToday.svelte',
		'routes/+layout.svelte',
		'lib/shell/state.svelte.ts',
		'lib/shell/Phone.svelte',
		'routes/sessions/+page.svelte',
		'lib/terminal/newSession.svelte.ts',
		'lib/TerminalDock.svelte',
		'lib/new-issue/state.svelte.ts',
		'lib/new-issue/Desktop.svelte',
		'lib/new-issue/Phone.svelte',
		'lib/goals-page/Desktop.svelte',
		'lib/goals-page/Phone.svelte',
		'lib/goal-page/Desktop.svelte',
		'lib/goal-page/Phone.svelte',
		'lib/issue-page/Desktop.svelte',
		'lib/issue-page/Phone.svelte',
		'lib/lane-page/Desktop.svelte',
		'lib/lane-page/Phone.svelte',
		'lib/issues-page/state.svelte.ts',
		'lib/issues-page/Desktop.svelte',
		'lib/issues-page/Phone.svelte',
		'lib/boardCards.svelte.ts',
		'lib/SessionPanels.svelte',
		'lib/inbox/state.svelte.ts',
		'lib/inbox/Desktop.svelte',
		'lib/inbox/Phone.svelte',
		'lib/terminal/session.svelte.ts',
		'lib/work-page/Desktop.svelte',
		'lib/work-page/Phone.svelte',
		'lib/settings-page/state.svelte.ts'
	];
	const missing = surfaces.filter((path) => {
		const source = sources.find((s) => s.path.split('\\').join('/') === path);
		assert.ok(source, `${path} exists`);
		return !/import \{[^}]*\bassistant\b[^}]*\} from '(#lib|\.\.?)\/mode\.svelte\.ts'/.test(source.text);
	});
	assert.deepEqual(missing, []);
});


void test('the mode store distinguishes Assistant, Pair and Quiet, and model-free Search reads neither helper', () => {
	const store = sources.find((s) => s.path.split('\\').join('/') === 'lib/mode.svelte.ts');
	assert.ok(store, 'mode.svelte.ts exists');
	assert.match(store.text, /export const assistant\b/);
	assert.match(store.text, /export const pairAvailable\b/);
	assert.match(store.text, /Mode\.ASSISTANT/);
	assert.match(store.text, /Mode\.PAIR/);
	assert.match(store.text, /Mode\.QUIET/);
	const search = sources.find((s) => s.path.split('\\').join('/') === 'lib/SearchPane.svelte');
	assert.ok(search, 'SearchPane.svelte exists');
	assert.doesNotMatch(search.text, /mode\.svelte\.ts|\bassistant\b|\bpairAvailable\b/);
});

void test('PairPane is a Pair surface: it reads pairAvailable, never assistant', () => {
	const pane = sources.find((s) => s.path.split('\\').join('/') === 'lib/PairPane.svelte');
	assert.ok(pane, 'PairPane.svelte exists');
	assert.match(pane.text, /import \{[^}]*\bpairAvailable\b[^}]*\} from '(#lib|\.)\/mode\.svelte\.ts'/);
	assert.doesNotMatch(pane.text, /\bassistant\b/);
});

void test('every page that offers pi offers its model', () => {
	const all = sources.map((s) => ({ ...s, path: s.path.split('\\').join('/') }));
	const svelte = all.filter((s) => s.path.endsWith('.svelte'));
	// Settings lists agents, each with its own model field: it starts nothing.
	const offers = svelte.filter((s) => /'pi'/.test(s.text) && !['lib/settings-page/Desktop.svelte', 'lib/settings-page/Phone.svelte'].includes(s.path));
	assert.ok(offers.some((s) => s.path === 'lib/NewTerminal.svelte'), 'the scan sees the pi choice');
	assert.deepEqual(offers.filter((s) => !/<PiModel\b/.test(s.text)).map((s) => s.path), []);
	// The phone's list of agents is starter.svelte.ts's; a form with its own `pi` makes its own list of models.
	const lists = all.filter((s) => s.path.endsWith('.svelte.ts') && /'pi'/.test(s.text) && /\.startTerminal\(/.test(s.text));
	assert.deepEqual(lists.map((s) => [s.path, /\bpiModels\(/.test(s.text)]), [
		['lib/terminal/newSession.svelte.ts', true]
	]);
	// The picker's value is sent: every call that starts a session names its model.
	const starts = all.flatMap((s) =>
		[...s.text.matchAll(/\.(?:startTerminal|startSetup|startLaneSetup|oneShot|continueGoal|startGroup)\(\{[^}]*\}/g)].map((m) => ({ path: s.path, call: m[0] }))
	);
	assert.ok(starts.length >= 8, `the scan sees every start: ${starts.length}`);
	assert.deepEqual(starts.filter((s) => !/\bmodel\b/.test(s.call)), []);
});

/**
 * Where the UI may read a feature flag: the store, and each doorway (a page, a menu entry, a panel) that checks one. Add
 * a file here only for a doorway, never for logic behind it (docs/adding-a-group.md, Feature flags).
 */
const FLAG_DOORWAYS = [
	'lib/flags.svelte.ts',
	// Settings › Features switches them.
	'lib/settings-page/sections.svelte.ts',
	// Settings › Adapters shows GitHub.
	'lib/settings-page/state.svelte.ts'
];

void test('feature flags are read only at doorways', () => {
	const reads = /\bflagOn\b|\bFlag\.[A-Z]|\bflags\.list\b|import[^;]*\bFlag\b[^;]*settings_pb/;
	for (const text of ['flagOn(x)', 'if (Flag.GITHUB)', 'flags.list.length', "import { Flag as F } from '../client/anvil/v1/settings_pb.ts';"]) assert.match(text, reads);
	for (const text of ['applyFlags(r.flags);', "import { Mode } from '../client/anvil/v1/settings_pb.ts';"]) assert.doesNotMatch(text, reads);
	const found = sources.filter((s) => reads.test(s.text)).map((s) => s.path.split('\\').join('/'));
	assert.deepEqual(found.sort(), FLAG_DOORWAYS);
});

void test('Anvil is an app on an iPhone\'s home screen: its icon is inside each page, and the content reaches the notch and the home bar', () => {
	const icon = readFileSync(join(root, 'lib/assets/home-icon.png')).toString('base64');
	const app = readFileSync(join(root, 'app.html'), 'utf8');
	const password = readFileSync(join(root, '../../../crates/server/src/access/password.html'), 'utf8').replace('{{icon}}', icon);
	for (const page of [app, password]) {
		assert.match(page, /<meta name="viewport" content="[^"]*\bviewport-fit=cover"/);
		assert.match(page, /<meta name="apple-mobile-web-app-capable" content="yes"/);
		// Never black-translucent: iOS then cuts the status bar's height off the page's end (bugs.webkit.org/313800).
		assert.match(page, /<meta name="apple-mobile-web-app-status-bar-style" content="black"/);
		assert.ok(page.includes(`<link rel="apple-touch-icon" href="data:image/png;base64,${icon}"`), 'the icon needs no request, which would need a sign-in');
	}
	// Without its cookie the manifest is refused; the password page has none to ask with.
	assert.match(app, /<link rel="manifest" href="\/manifest\.webmanifest" crossorigin="use-credentials"/);
	assert.doesNotMatch(password, /rel="manifest"/);
	for (const side of ['top', 'right', 'bottom', 'left']) {
		assert.ok(password.includes(`env(safe-area-inset-${side})`), side);
		assert.ok(readFileSync(join(root, 'routes/+layout.svelte'), 'utf8').includes(`env(safe-area-inset-${side})`), side);
	}
});

/** What a layout may not import: the server's calls, and the machines that make them. */
const CALLS = /from '(?:[^']*\/(?:api|optimistic|machine)\.ts|@connectrpc\/[^']*|xstate)'|\bfetch\(/;

void test('a layout file holds no behaviour: it never calls the server', () => {
	for (const text of ["import { inbox } from '#lib/api.ts';", "import { startRequest } from '../optimistic.ts';", "import { createActor } from 'xstate';", "await fetch('/api')"]) assert.match(text, CALLS);
	for (const text of ["import type { Inbox } from './state.svelte.ts';", "import type { Proposal } from '../../client/anvil/v1/issue_pb.ts';"]) assert.doesNotMatch(text, CALLS);
	const layouts = sources.filter((s) => /(^|[\\/])(Desktop|Phone)\w*\.svelte$/.test(s.path));
	for (const kind of ['Desktop', 'Phone']) assert.ok(layouts.filter((s) => s.path.endsWith(`${kind}.svelte`)).length >= 2, `the scan sees the ${kind} layouts`);
	assert.deepEqual(layouts.filter((s) => CALLS.test(s.text)).map((s) => s.path), [], "a call belongs in the page's state.svelte.ts, which both layouts use");
});

void test('every page has a phone layout or is listed as waiting for one', () => {
	const pages = sources.map((s) => ({ ...s, path: s.path.split('\\').join('/') })).filter((s) => /^routes\/(.*\/)?\+page\.svelte$/.test(s.path));
	assert.ok(pages.length >= 19, `the scan sees the pages: ${pages.length}`);
	const wrong = pages.flatMap(({ path, text }) => {
		const route = `/${path.slice('routes/'.length, -'+page.svelte'.length).replace(/\/$/, '')}`;
		// Undefined for a page nobody listed, whatever its type says.
		const layout = (phonePage(route as RouteId, new URLSearchParams()) as { layout: string } | undefined)?.layout;
		// Two layouts, picked by the window's size; or one page of the phone's own controls, shown at any size.
		const both = /\/Phone\.svelte'/.test(text) && /\/Desktop\.svelte'/.test(text) && /\{#if phoneWindow\(\)\}<Phone\b/.test(text);
		const drawn = both || /import \{[^}]*\bPhone\w+[^}]*\} from '@anvil\/design-system'/.test(text);
		if (!layout) return [`${route} is not in lib/shell/pages.ts`];
		if (layout === 'ready') return drawn ? [] : [`${route} says it is ready, and draws no phone layout`];
		if (layout === 'never') return /\bOpenOnComputer\b/.test(text) ? [] : [`${route} doesn't say that it needs a computer`];
		return drawn ? [`${route} has a phone layout: take it off the waiting list (${layout})`] : [];
	});
	assert.deepEqual(wrong, [], 'docs/adding-a-group.md, "Both layouts"');
});

/** A pull request's tabs that a phone's page doesn't draw. */
const undrawn = (phone: string) => PR_TABS.filter((tab) => !phone.includes(`<Phone${tab[0].toUpperCase()}${tab.slice(1)} `));

void test("each of a pull request's tabs has a phone layout", () => {
	assert.deepEqual(undrawn('<PhoneSummary {view} /><PhoneChanges {view} />'), ['commits', 'checks', 'guide', 'review']);
	const text = (path: string) => sources.find((s) => s.path.split('\\').join('/') === path)?.text ?? '';
	assert.deepEqual(undrawn(text('lib/pr/Phone.svelte')), [], 'docs/adding-a-group.md, "Both layouts"');
	// A local review has the same tabs, and nothing to sum up.
	assert.deepEqual(undrawn(text('lib/local-review/Phone.svelte')), ['summary'], 'docs/adding-a-group.md, "Both layouts"');
});

/** Handlers that reach a call and don't go through `press`, each with why. Add one only for a reason like these. */
const PRESS_EXCEPTIONS: [RegExp, string][] = [
	[/\brun\.(send|stop|watch)\b|^pair\.start$/, 'a chat shows its own turn, with Stop'],
	[/\btick\( prRef|\bchanges\.(mark|undo|readNext)\b|\bguide\.toggle\b|\blist\.(mute|unsnooze)\b|\bsnooze\(p\.|^snoozeCustom$/, 'an optimistic action: the page shows it at once (optimistic.ts)'],
	[/\bterminals\.(move|remove|add)\b/, 'a setting shows at once and says how its save went (setting.svelte.ts)'],
	[/\blist\.edit\(|^onSort: /, 'a filter or an order: the next one may be picked before the list follows'],
	[/^onStar: /, 'an optimistic action: the page shows it at once (optimistic.ts)'],
	[/^(onAction|onQueue|onRemove|onClear|onrefresh): /, "the component's own buttons go through press (design-system.test.ts, SyncLine)"],
	[/\bloadPresets\(|\breadSection\(|^toggleSearch$/, 'opens something, and only reads for it'],
	[/\bhidden\.show\(r\)|^\(\) => (show\(r\)|inbox\.(toggleTag|pickMention)\(s(\.id)?\)|\(\(commentOpen = false\).*)$/, 'calls nothing: another function has its name']
];

void test('a button that calls Anvil goes through press', () => {
	const sample = (handler: string, script = '') =>
		callers([
			{ path: 'lib/api.ts', text: '' },
			{ path: 'lib/a.svelte.ts', text: "import { work } from './api.ts';\nexport class A {\n\tshut = false;\n\t#act = (call: () => Promise<unknown>) => call();\n\tqueue = () => this.#act(() => work.addWork({}));\n\tread = () => this.#act(() => work.getWork({}));\n\ttoggle = () => (this.shut = !this.shut);\n}" },
			{ path: 'lib/B.svelte', text: `<script lang="ts">\n\timport { A } from './a.svelte.ts';\n\timport { work } from './api.ts';\n\tconst view = new A();\n\t${script}\n</script>\n<div><button onclick={${handler}}>Go</button></div>` }
		]).map((h) => h.pressed);
	for (const handler of ['view.queue', '() => view.queue()', '() => work.addWork({})', '() => { void view.queue(); }']) assert.deepEqual(sample(handler), [false], handler);
	assert.deepEqual(sample('go', 'async function go() { await view.queue(); }'), [false], "a component's own function");
	assert.deepEqual(sample('press(() => view.queue())'), [true]);
	assert.deepEqual(sample('then(view.queue)', 'const then = (act: () => Promise<unknown>) => press(async () => { await act(); });'), [true], 'made with press');
	assert.deepEqual(sample('shut ? undefined : () => view.queue()'), [false], 'a choice between nothing and a call');
	assert.deepEqual(sample('shut ? undefined : press(() => view.queue())'), [true]);
	const far = [
		{ path: 'lib/api.ts', text: '' },
		{ path: 'lib/a.ts', text: "import { work } from './api.ts';\nexport class A {\n\tqueue = () => work.addWork({});\n}" },
		{ path: 'lib/page.ts', text: "import { A } from './a.ts';\nexport class Page {\n\ta = new A();\n}" }
	];
	const over = (template: string) => callers([...far, { path: 'lib/B.svelte', text: `<script lang="ts">\n\timport type { Page } from './page.ts';\n\tlet { page }: { page: Page } = $props();\n\tasync function go() { await page.a.queue(); }\n</script>\n${template}` }]).map((h) => h.code);
	assert.deepEqual(over('<button onclick={() => go()}>Go</button>'), ['() => go()'], "a component's function over its page's part");
	assert.deepEqual(over('<Panel onAction={() => go()} onchange={() => go()} />'), ['onAction: () => go()'], 'handed to a component with buttons');
	for (const handler of ['view.toggle', '() => view.read()', '() => (open = true)']) assert.deepEqual(sample(handler), [], handler);

	const found = callers(sources.map((s) => ({ ...s, path: s.path.split('\\').join('/') })));
	assert.ok(found.length > 300, `the scan sees the buttons: ${found.length}`);
	assert.deepEqual(found.filter((h) => h.loose && h.pressed).map((h) => `${h.path}: ${h.code}`), [], 'a sheet stays open while its row works, so the other rows are off: disabled={view.busy}');
	const loose = found.filter((h) => !h.pressed);
	assert.deepEqual(loose.filter((h) => !PRESS_EXCEPTIONS.some(([what]) => what.test(h.code))).map((h) => `${h.path}: ${h.code}`), [], "wrap it: onclick={press(() => …)} (docs/adding-a-group.md, UI)");
	assert.deepEqual(PRESS_EXCEPTIONS.filter(([what]) => !loose.some((h) => what.test(h.code))).map(([what]) => String(what)), [], 'an exception nothing needs any more');
});

// Settings' behaviour, once for both layouts: which sections show, the one that is open, and each section's class. Every
// setting saves by itself (setting.svelte.ts).
import { ConnectError } from '@connectrpc/connect';
import type { SettingsSection } from '@anvil/design-system';
import { onMount, untrack } from 'svelte';
import { page } from '$app/state';
import { ai, loadAi } from '#lib/ai.svelte.ts';
import { health, settings } from '#lib/api.ts';
import { flagOn } from '#lib/flags.svelte.ts';
import { watchHealth } from '#lib/health.svelte.ts';
import { inTauri } from '#lib/ipc.ts';
import { assistant, pairAvailable } from '#lib/mode.svelte.ts';
import { phoneWindow } from '#lib/phone.svelte.ts';
import { Flag } from '../../client/anvil/v1/settings_pb.ts';
import { Ai, Briefings, Pair } from './ai.svelte.ts';
import { BrowserAccess } from './browserAccess.svelte.ts';
import { Forgejo } from './forgejo.svelte.ts';
import { Appearance, Code, Features, JobLogs, Projects, SessionTools } from './sections.svelte.ts';
import { Notifications } from './notifications.svelte.ts';
import { Saves } from './setting.svelte.ts';
import { Terminals } from './terminals.svelte.ts';

const SECTIONS = [
	{ title: 'Adapters', description: 'Each adds a service to Anvil. Anvil works with none of them: issues, Local PRs, checks, goals and the editor live on this machine.' },
	{ title: 'Appearance', description: 'Saved as you change it, on this device only.' },
	{ title: 'Browser access', description: 'Use this Anvil from a browser, behind one password. The desktop app never asks for it.' },
	{
		title: 'Notifications',
		description:
			"Off until you turn them on, for the browser you are using. Each goes, encrypted, through the browser's own push service (Apple's or Google's), which can't read it. They stop when this browser is signed out, as after 30 days without opening Anvil."
	},
	{ title: 'Projects', description: "Anvil's own: each issue in a linked repository gets a key, PREFIX-N. No forge needed." },
	{ title: 'Forgejo', description: 'Optional. Your pull requests and their reviews on a Forgejo server, beside Local PRs.' },
	{
		title: 'Job logs',
		description:
			"Anvil keeps each completed job's log so it is not read from Forgejo again. By default it keeps 30 days and 500 MB, removing the oldest first. Leave both empty to keep every log."
	},
	{ title: 'AI', description: 'Optional. AI reviews, guides, chats and briefings run through pi, with your models.' },
	{
		title: 'Pair',
		description:
			"Pair's own model and thinking level (empty uses Settings › AI's) and the max searches and fetches per answer. Anvil's built-in search needs no search-server setup."
	},
	{ title: 'Briefings', description: 'Briefings are written only when you ask: Brief all on the queue, or Brief on a row.' },
	{
		title: 'Terminals',
		description:
			'What a Claude Code or pi session in the Local tab runs, as a command line. Empty runs claude or pi from your PATH. A Shell session runs your login shell.'
	},
	{
		title: 'Session tools',
		description:
			"What Anvil installs for its New issue, goal setup and group sessions, into its own Claude Code and pi directories (never yours): i-have-adhd, always on, and ponytail, ultra, in both; pi-subagents in pi. Missing ones are installed when Anvil starts; updates run only when you ask."
	},
	{ title: 'Code intelligence', description: 'Saved as you switch.' },
	{ title: 'Features', description: 'Parts of Anvil you can switch on or off, some of them unfinished. Saved as you switch, for every repository.' },
	{ title: 'Diagnostics' }
] as const satisfies SettingsSection[];
export type SectionTitle = (typeof SECTIONS)[number]['title'];

// Quiet mode leaves out the AI's sections and Pair (their settings are kept, and show again in Assistant mode);
// Pair stays in Assistant and Pair mode, hidden only in Quiet mode.
const AI_SECTIONS: SectionTitle[] = ['AI', 'Briefings', 'Terminals', 'Session tools'];
/** The sections of what `GetSettings` answers: unread, they have no field to change. */
const STORED: SectionTitle[] = ['Forgejo', 'Job logs', 'AI', 'Pair', 'Briefings', 'Terminals', 'Code intelligence'];

export const slug = (title: string) => title.toLowerCase().replaceAll(' ', '-');

/** Settings of one page: create it as the page starts. It outlives a change of section and of layout, with what was typed. */
export class SettingsPage {
	readonly saves = new Saves();
	readonly forgejo = new Forgejo(this.saves);
	readonly jobLogs = new JobLogs(this.saves);
	readonly ai = new Ai(this.saves);
	readonly pair = new Pair(this.saves, this.ai);
	readonly briefings = new Briefings(this.saves);
	readonly terminals = new Terminals(this.saves);
	readonly code = new Code(this.saves);
	readonly appearance = new Appearance();
	readonly access = new BrowserAccess();
	readonly notifications = new Notifications();
	readonly projects = new Projects();
	readonly sessionTools = new SessionTools();
	readonly features = new Features();

	/** Fields stay disabled until the stored settings load, so a late reply can't overwrite what was typed. */
	loaded = $state(false);
	/** Why the stored settings couldn't be read. */
	#unread = $state('');
	status = $state('connecting…');
	version = $state('');

	readonly sections = $derived(
		SECTIONS.filter(({ title }) => {
			if (title === 'Pair') return pairAvailable();
			// The app's window has a scale and a phone its text size; a computer's browser has its own zoom.
			if (title === 'Appearance') return inTauri() || phoneWindow();
			// The app's window has no sign-in to send them to.
			if (title === 'Notifications') return !inTauri();
			return !AI_SECTIONS.includes(title) || assistant();
		})
	);
	/** The section the URL names (`?section=ai`), when it shows in this mode: on a phone, else the list does. */
	readonly named = $derived(this.sections.find((x) => slug(x.title) === page.url.searchParams.get('section')));
	/** One at a time. */
	readonly current = $derived(this.named ?? this.sections[0]);
	readonly unread = $derived(STORED.includes(this.current.title) ? this.#unread : '');

	/** Each service, what it adds and its state; the section slug sets it up (none: not available). */
	readonly adapters = $derived([
		{ id: 'forgejo', name: 'Forgejo', adds: 'Remote pull requests, their reviews and CI from a Forgejo server.', state: this.forgejo.status?.hasToken ? this.forgejo.line : 'Not set up', section: 'forgejo' },
		...(flagOn(Flag.GITHUB)
			? [{ id: 'github', name: 'GitHub', adds: 'Pull requests on GitHub, with several accounts signed in at once.', state: 'Not available yet', section: '' }]
			: []),
		// Quiet mode: no Models adapter (its settings are kept).
		...(assistant()
			? [
					{
						id: 'models',
						name: 'Models',
						adds: 'AI reviews, guides, chats and briefings through pi.',
						state: ai.models.length ? `${ai.models.length} ${ai.models.length === 1 ? 'model' : 'models'}` : `Off${ai.unavailable ? `: ${ai.unavailable}` : ''}`,
						section: 'ai'
					}
				]
			: [])
	]);

	constructor() {
		$effect(() => {
			const watch = { 'Session tools': (s: AbortSignal) => this.sessionTools.watch(s), 'Browser access': (s: AbortSignal) => this.access.watch(s), Notifications: (s: AbortSignal) => this.notifications.watch(s), Diagnostics: watchHealth }[this.current.title as string];
			if (!watch) return;
			const stop = new AbortController();
			untrack(() => void watch(stop.signal));
			return () => stop.abort();
		});
		$effect(() => {
			if (this.current.title === 'Projects') untrack(() => void this.projects.load());
		});
		onMount(() => {
			void health.check({}).then(
				(r) => ((this.status = r.status), (this.version = r.version)),
				(e: Error) => (this.status = `error: ${e.message}`)
			);
			void Promise.all([this.#load(), this.forgejo.load()]).then(() => (this.loaded = true));
			void loadAi();
		});
	}

	async #load() {
		try {
			const s = (await settings.getSettings({})).settings;
			if (!s) throw new Error('Anvil sent none.');
			for (const { settings } of [this.forgejo, this.jobLogs, this.ai, this.pair, this.briefings, this.terminals, this.code]) for (const x of settings) x.load(s);
		} catch (e) {
			this.#unread = `Your settings couldn't be read: ${ConnectError.from(e).rawMessage}`;
		}
	}
}

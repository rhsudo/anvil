<script lang="ts">
	import Title from '#lib/Title.svelte';
	import { onMount, untrack } from 'svelte';
	import { auth, health, issue, local, settings, terminal } from '#lib/api.ts';
	import type { Project } from '../client/anvil/v1/issue_pb.ts';
	import type { LocalRepo } from '../client/anvil/v1/local_pb.ts';
	import BrowserAccess from '#lib/BrowserAccess.svelte';
	import { ai, loadAi } from '#lib/ai.svelte.ts';
	import { applyFlags, flagOn, flags } from '#lib/flags.svelte.ts';
	import { nextScale, savedScale, setScale } from '#lib/appScale.ts';
	import { server, watchHealth } from '#lib/health.svelte.ts';
	import { inTauri } from '#lib/ipc.ts';
	import { ConnectError } from '@connectrpc/connect';
	import type { AuthStatus } from '../client/anvil/v1/auth_pb.ts';
	import { AgentKind, Flag, type CodeIntelligence, type FlagState, type Settings, type WatchSessionToolsResponse } from '../client/anvil/v1/settings_pb.ts';
	import { btn, CheckboxField, IconButton, navItem, SelectField, SettingsForm, TextArea, TextField, Toolbar, toolbarSub } from '@anvil/design-system';
	import { page } from '$app/state';
	import { beforeNavigate } from '$app/navigation';
	import { resolve } from '$app/paths';
	import type { SettingsSection } from '@anvil/design-system';
	import { assistant, pairAvailable } from '#lib/mode.svelte.ts';
	import { sessions } from '#lib/terminals.svelte.ts';

	let status = $state('connecting…');
	let version = $state('');
	let baseUrl = $state('');
	let watched = $state('');
	let inactivityDays = $state('30');
	/** Job log limits; empty (or 0) keeps every log. */
	let logDays = $state('');
	let logMb = $state('');
	/** Defaults for a new chat, from the models pi lists; why pi is unavailable, if it is. */
	const models = $derived(ai.models);
	const piUnavailable = $derived(ai.unavailable);
	let aiModel = $state('');
	let aiThinking = $state('');
	const aiLevels = $derived(models.find((m) => m.id === aiModel)?.thinking ?? []);
	/** The model for briefings; empty uses the AI model with thinking off. */
	let briefModel = $state('');
	let briefThinking = $state('');
	const briefLevels = $derived(models.find((m) => m.id === briefModel)?.thinking ?? []);
	/** Settings › Pair: its own model and thinking (empty uses Settings › AI's) and per-answer budgets. */
	let pairModel = $state('');
	let pairThinking = $state('');
	let pairSearches = $state('3');
	let pairFetches = $state('3');
	const pairLevels = $derived(models.find((m) => m.id === (pairModel || aiModel))?.thinking ?? []);
	/** How many model calls run at once (G8). */
	let modelCalls = $state('1');
	let reviewMinutes = $state('120');
	let stallMinutes = $state('5');
	// Settings › AI › Review sessions: the CLI and model a group's review session runs (pi by default).
	let reviewCli = $state(String(AgentKind.PI));
	let reviewModel = $state('');
	/** The commands agent terminals start; empty runs `claude` or `pi` from PATH. */
	let claudeCommand = $state('');
	let piCommand = $state('');
	/** The agents that take queued work, in turn: a CLI and its model (empty: the CLI's default). */
	let agents = $state<{ kind: AgentKind; model: string }[]>([]);
	const cliOptions = [
		{ value: String(AgentKind.CLAUDE), label: 'Claude Code' },
		{ value: String(AgentKind.PI), label: 'pi' }
	];
	/** The point of contact: the repository session that answers in the reader's place (UNSPECIFIED: none). */
	let contact = $state<AgentKind>(AgentKind.UNSPECIFIED);
	let contactDecides = $state(false);
	let contactMerges = $state(false);
	const contactOptions = [{ value: String(AgentKind.UNSPECIFIED), label: 'None: I answer' }, ...cliOptions];
	function moveAgent(i: number, by: number) {
		const next = [...agents];
		[next[i], next[i + by]] = [next[i + by], next[i]];
		agents = next;
	}
	let saveMessage = $state('');
	let token = $state('');
	let authStatus = $state<AuthStatus | undefined>();
	let authError = $state('');
	let authBusy = $state(false);
	// Forms stay disabled until the stored state loads, so a late reply cannot overwrite what was typed.
	let loaded = $state(false);
	/** The stored settings, as last loaded or saved: code intelligence saves on each switch, with the rest unchanged. */
	let stored = $state<Settings | undefined>();
	let code = $state({ enabled: true, showScope: true, disabledLanguages: [] as string[] });
	let codeMessage = $state('');
	// The grammars Anvil bundles (crates/core syntax_scope), by the names Settings stores.
	const LANGUAGES: [string, string][] = [
		['typescript', 'TypeScript'],
		['tsx', 'TSX'],
		['javascript', 'JavaScript'],
		['rust', 'Rust'],
		['go', 'Go'],
		['python', 'Python'],
		['java', 'Java'],
		['csharp', 'C#'],
		['json', 'JSON'],
		['yaml', 'YAML']
	];

	/** A model select's options: the empty default, a stored model pi no longer lists (kept as it is rather than turning
	 * into the default on the next save), then pi's models. */
	function modelOptions(empty: string, current: string) {
		const gone = current && models.length && !models.some((m) => m.id === current);
		return [
			{ value: '', label: empty },
			...(gone ? [{ value: current, label: `${current} · not in models.json` }] : []),
			...models.map((m) => ({ value: m.id, label: `${m.name} · ${m.id}` }))
		];
	}
	const levelOptions = (levels: string[], empty = 'Lowest') => [{ value: '', label: empty }, ...levels.map((l) => ({ value: l, label: l }))];

	// The session tools' states, live while their section shows: each open stream holds one of the browser's six connections.
	let tools = $state<WatchSessionToolsResponse>();
	let toolsError = $state('');
	$effect(() => {
		if (current.title !== 'Session tools') return;
		const stop = new AbortController();
		void (async () => {
			while (!stop.signal.aborted) {
				try {
					for await (const r of settings.watchSessionTools({}, { signal: stop.signal })) tools = r;
				} catch (e) {
					if (stop.signal.aborted) return;
					toolsError = ConnectError.from(e).rawMessage;
				}
				await new Promise((r) => setTimeout(r, 2000));
			}
		})();
		return () => stop.abort();
	});
	async function runTools(update: boolean) {
		toolsError = '';
		try {
			await settings.runSessionTools({ update });
		} catch (e) {
			toolsError = ConnectError.from(e).rawMessage;
		}
	}

	// Settings › Projects: Anvil's own, saved by each action (no Save). The server checks every prefix and link.
	let projects = $state<Project[]>([]);
	let repos = $state<LocalRepo[]>([]);
	let projectName = $state('');
	let projectPrefix = $state('');
	let projectMessage = $state('');
	/** The repository picked to link, by project id. */
	let linkPick = $state<Record<string, string>>({});
	const unlinked = $derived(repos.filter((r) => !projects.some((p) => p.repos.includes(r.path))));
	const folder = (path: string) => path.split('/').filter(Boolean).pop() ?? path;
	/** Runs one project action; its refusal is the server's words. Then reads the projects and repositories again. */
	async function projectCall(action: () => Promise<unknown>) {
		projectMessage = '';
		try {
			await action();
		} catch (e) {
			projectMessage = ConnectError.from(e).rawMessage;
		}
		try {
			const [p, l] = await Promise.all([issue.listAnvilProjects({}), local.getLocal({})]);
			[projects, repos] = [p.projects, l.repos];
		} catch (e) {
			projectMessage ||= ConnectError.from(e).rawMessage;
		}
	}
	$effect(() => {
		if (current.title === 'Projects') untrack(() => void projectCall(async () => {}));
	});

	let scale = $state(savedScale());
	let scaleError = $state('');
	async function rescale(to: number | undefined) {
		if (!to) return;
		try {
			await setScale(to);
			scale = to;
			scaleError = '';
		} catch (e) {
			scaleError = `Not changed: ${e instanceof Error ? e.message : String(e)}`;
		}
	}

	// Settings › Features: saved as you switch. A switch shows what was asked until the server answers, then its word.
	let flagAsked = $state<Record<string, boolean>>({});
	let flagMessage = $state('');
	async function switchFlag(f: FlagState, on: boolean) {
		flagAsked[f.id] = on;
		flagMessage = '';
		try {
			applyFlags((await settings.setFlag({ flag: f.flag, on })).flags);
		} catch (e) {
			flagMessage = `Not saved: ${ConnectError.from(e).rawMessage}`;
		} finally {
			delete flagAsked[f.id];
		}
	}

	const allSections: SettingsSection[] = [
		{ title: 'Adapters', description: 'Each adds a service to Anvil. Anvil works with none of them: issues, Local PRs, checks, goals and the editor live on this machine.' },
		{ title: 'Appearance', description: 'Saved as you change it, on this Mac.' },
		{ title: 'Browser access', description: 'Use this Anvil from a browser, behind one password. The desktop app never asks for it.' },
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
	];

	// Quiet mode leaves out the AI's sections and Pair (their settings are kept, and show again in Assistant mode);
	// Pair stays in Assistant and Pair mode, hidden only in Quiet mode.
	const AI_SECTIONS = ['AI', 'Briefings', 'Terminals', 'Session tools'];
	const sections = $derived(
		allSections.filter((x) => {
			if (x.title === 'Pair') return pairAvailable();
			// A browser tab has its browser's own zoom.
			if (x.title === 'Appearance') return inTauri();
			if (AI_SECTIONS.includes(x.title)) return assistant();
			return true;
		})
	);

	// One section at a time, picked in the inner sidebar and named in the URL (`?section=ai`); the fields stay in this one
	// page, so an edit survives a switch and Save still saves every section.
	const slug = (title: string) => title.toLowerCase().replaceAll(' ', '-');
	const current = $derived(sections.find((x) => slug(x.title) === page.url.searchParams.get('section')) ?? sections[0]);

	// Unsaved edits: each Save-backed section's fields against what was last loaded or saved (a typed token counts too).
	const fields = (): Record<string, string[]> => ({
		Forgejo: [baseUrl, watched, inactivityDays],
		'Job logs': [logDays, logMb],
		AI: [aiModel, aiThinking, modelCalls, reviewMinutes, stallMinutes, reviewCli, reviewModel],
		Pair: [pairModel, pairThinking, pairSearches, pairFetches],
		Briefings: [briefModel, briefThinking],
		Terminals: [claudeCommand, piCommand, JSON.stringify(agents), String(contact), String(contactDecides), String(contactMerges)]
	});
	const snapshot = () => Object.fromEntries(Object.entries(fields()).map(([k, v]) => [k, JSON.stringify(v)]));
	let baseline = $state<Record<string, string>>({});
	const unsaved = $derived.by(() => {
		const now = snapshot();
		return new Set(loaded ? Object.keys(now).filter((k) => now[k] !== baseline[k] || (k === 'Forgejo' && token !== '')) : []);
	});
	beforeNavigate((nav) => {
		if (!unsaved.size || nav.to?.url.pathname === page.url.pathname) return;
		if (nav.type === 'leave' || !confirm(`Unsaved settings in ${[...unsaved].join(', ')}. Leave without saving?`)) nav.cancel();
	});

	const authLine = $derived(
		authError ||
			(authStatus?.login
				? `Signed in as ${authStatus.login} · Forgejo ${authStatus.forgejoVersion}`
				: authStatus?.problem || (authStatus?.hasToken ? '' : 'Not signed in'))
	);

	// Settings › Adapters: each service, what it adds and its state; the section slug sets it up (none: not available).
	const adapters = $derived([
		{ id: 'forgejo', name: 'Forgejo', adds: 'Remote pull requests, their reviews and CI from a Forgejo server.', state: authStatus?.hasToken ? authLine : 'Not set up', section: 'forgejo' },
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
						state: models.length ? `${models.length} ${models.length === 1 ? 'model' : 'models'}` : `Off${piUnavailable ? `: ${piUnavailable}` : ''}`,
						section: 'ai'
					}
				]
			: [])
	]);

	/** True when the call succeeded. */
	async function authCall(call: () => Promise<{ status?: AuthStatus }>): Promise<boolean> {
		authBusy = true;
		try {
			authStatus = (await call()).status;
			authError = '';
			return true;
		} catch (e) {
			authError = ConnectError.from(e).rawMessage;
			return false;
		} finally {
			authBusy = false;
		}
	}

	const LOSES_ACCESS = "Every running agent loses Anvil's tools until you restart it.";

	/** Sign out revokes agents' access too, so it asks first while one runs. */
	async function signOut() {
		const agentRuns = sessions.list.some((s) => s.running && s.kind !== 'shell');
		if (agentRuns && !confirm(`Sign out of Forgejo? ${LOSES_ACCESS}`)) return;
		if (await authCall(() => auth.clearToken({}))) return;
		// The token may be gone though the revoke failed: show which, beside the error.
		const now = await auth.getAuth({}).catch(() => undefined);
		if (now) authStatus = now.status;
	}

	let revokeBusy = $state(false);
	let revokeMessage = $state('');
	async function revokeAccess() {
		if (!confirm(`Revoke agents' access? ${LOSES_ACCESS}`)) return;
		revokeBusy = true;
		try {
			await terminal.revokeAgentAccess({});
			revokeMessage = 'Revoked. Restart an agent to give it access again.';
		} catch (e) {
			revokeMessage = `Not revoked: ${ConnectError.from(e).rawMessage}`;
		} finally {
			revokeBusy = false;
		}
	}

	async function saveToken(event: SubmitEvent) {
		event.preventDefault();
		// Kept on failure so a typo can be fixed without pasting again.
		if (await authCall(() => auth.setToken({ token }))) token = '';
	}

	// The tick: the event stream, open only while Diagnostics shows.
	$effect(() => {
		if (current.title !== 'Diagnostics') return;
		const abort = new AbortController();
		void watchHealth(abort.signal);
		return () => abort.abort();
	});

	onMount(() => {
		void health.check({}).then(
			(r) => ((status = r.status), (version = r.version)),
			(e: Error) => (status = `error: ${e.message}`)
		);
		void Promise.allSettled([
			settings.getSettings({}).then((r) => show(r.settings)),
			authCall(() => auth.getAuth({}))
		]).then(() => (loaded = true));
		void loadAi();
	});

	function show(s: Settings | undefined) {
		stored = s;
		const c: Partial<CodeIntelligence> = s?.codeIntelligence ?? {};
		code = { enabled: c.enabled ?? true, showScope: c.showScope ?? true, disabledLanguages: [...(c.disabledLanguages ?? [])] };
		baseUrl = s?.forgejoBaseUrl ?? '';
		watched = (s?.watchedRepos ?? []).join('\n');
		inactivityDays = String(s?.prInactivityDays ?? 30);
		logDays = s?.jobLogs?.maxAgeDays ? String(s.jobLogs.maxAgeDays) : '';
		logMb = s?.jobLogs?.maxTotalMb ? String(s.jobLogs.maxTotalMb) : '';
		aiModel = s?.ai?.model ?? '';
		aiThinking = s?.ai?.thinking ?? '';
		pairModel = s?.pair?.model ?? '';
		pairThinking = s?.pair?.thinking ?? '';
		pairSearches = String(s?.pair?.maxSearches ?? 3);
		pairFetches = String(s?.pair?.maxFetches ?? 3);
		briefModel = s?.briefings?.model ?? '';
		briefThinking = s?.briefings?.thinking ?? '';
		modelCalls = String(s?.modelCalls?.atOnce || 1);
		reviewMinutes = String(s?.reviewLimit?.minutes || 120);
		stallMinutes = String(s?.stallLimit?.minutes || 5);
		reviewCli = String(s?.reviewSession?.kind || AgentKind.PI);
		reviewModel = s?.reviewSession?.model ?? '';
		claudeCommand = s?.terminals?.claudeCommand ?? '';
		piCommand = s?.terminals?.piCommand ?? '';
		agents = (s?.agents?.agents ?? []).map((a) => ({ kind: a.kind, model: a.model }));
		contact = s?.agents?.contact ?? AgentKind.UNSPECIFIED;
		contactDecides = s?.agents?.contactDecides ?? false;
		contactMerges = s?.agents?.contactMerges ?? false;
		baseline = snapshot();
	}

	async function saveCode(next: typeof code) {
		// Without the stored settings, saving would send an empty base URL, which also signs out.
		const s = stored;
		if (!s) return;
		code = next;
		try {
			const r = await settings.updateSettings({
				settings: {
					forgejoBaseUrl: s.forgejoBaseUrl,
					watchedRepos: s.watchedRepos,
					prInactivityDays: s.prInactivityDays,
					codeIntelligence: next
				}
			});
			stored = r.settings;
			codeMessage = '';
		} catch (e) {
			codeMessage = `Not saved: ${ConnectError.from(e).rawMessage}`;
			show(stored);
		}
	}

	async function save(event: SubmitEvent) {
		event.preventDefault();
		try {
			const r = await settings.updateSettings({
				settings: {
					forgejoBaseUrl: baseUrl,
					watchedRepos: watched.split('\n'),
					prInactivityDays: Number(inactivityDays),
					jobLogs: { maxAgeDays: Number(logDays), maxTotalMb: Number(logMb) },
					// With no levels known (pi unavailable, or the model gone), the stored level is kept.
					ai: { model: aiModel, thinking: !aiLevels.length || aiLevels.includes(aiThinking) ? aiThinking : '' },
					pair: {
						model: pairModel,
						thinking: !pairLevels.length || pairLevels.includes(pairThinking) ? pairThinking : '',
						maxSearches: Number(pairSearches),
						maxFetches: Number(pairFetches)
					},
					briefings: { model: briefModel, thinking: !briefLevels.length || briefLevels.includes(briefThinking) ? briefThinking : '' },
					modelCalls: { atOnce: Number(modelCalls) || 1 },
					reviewLimit: { minutes: Number(reviewMinutes) || 120 },
					stallLimit: { minutes: Number(stallMinutes) || 5 },
					reviewSession: { kind: Number(reviewCli) as AgentKind, model: reviewModel },
					terminals: { claudeCommand, piCommand },
					agents: { agents, contact, contactDecides: contact !== AgentKind.UNSPECIFIED && contactDecides, contactMerges: contact !== AgentKind.UNSPECIFIED && contactDecides && contactMerges }
				}
			});
			show(r.settings);
			saveMessage = 'Saved';
			// A new host forgets the token on the server; show that.
			void authCall(() => auth.getAuth({}));
		} catch (e) {
			saveMessage = `Not saved: ${(e as Error).message}`;
		}
	}
</script>

<Title page="Settings" />

<!-- The fields sit in the design system's panels, so they can't share one <form> element: each points at its form by id,
     so Enter still submits it and Save in the toolbar submits the settings. Code intelligence saves on each switch. -->
<form id="settings-form" onsubmit={save} hidden></form>
<form id="token-form" onsubmit={saveToken} hidden></form>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title="Settings">
		<span role="status" class={toolbarSub}
			><!-- A refused save says why before anything else: its edits are still unsaved, and that alone would hide the reason. -->{#if saveMessage.startsWith('Not saved')}{saveMessage}{:else if unsaved.size}<span class="text-[var(--ds-warning)]" data-testid="unsaved">● Unsaved changes</span>{:else}{saveMessage}{/if}</span
		>
		<button type="submit" form="settings-form" class={btn('primary')} disabled={!loaded}>Save</button>
	</Toolbar>
	<div class="grid min-h-0 grid-cols-[200px_minmax(0,1fr)]">
		<nav class="min-h-0 overflow-y-auto border-r border-[var(--ds-line)] p-2 pb-6" aria-label="Settings sections">
			{#each sections as x (x.title)}
				<a class={navItem} href="{resolve('/')}?section={slug(x.title)}" aria-current={x === current ? 'page' : undefined}
					>{x.title}{#if unsaved.has(x.title)}<span class="ml-auto size-1.5 rounded-full bg-[var(--ds-warning)]" title="Unsaved changes"></span>{/if}</a
				>
			{/each}
		</nav>
	<SettingsForm sections={[current]}>
		{#snippet children(section: SettingsSection)}
			{#if section.title === 'Adapters'}
				<ul class="m-0 grid list-none p-0" aria-label="Adapters">
					{#each adapters as a (a.id)}
						<li class="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-6 border-b border-[var(--ds-line)] py-3.5 font-sans" data-testid="adapter-{a.id}">
							<span class="grid gap-0.5">
								<span class="text-[13px] font-medium text-foreground">{a.name}</span>
								<span class="text-[12px] leading-[1.45] text-muted-foreground">{a.adds}</span>
								<span class="text-[12px] text-muted-foreground">{a.state}</span>
							</span>
							{#if a.section}<a class={btn()} href="{resolve('/')}?section={a.section}">Set up</a>{/if}
						</li>
					{/each}
				</ul>
			{:else if section.title === 'Appearance'}
				<div role="group" aria-label="Scale" class="flex items-center gap-3 py-3.5 font-sans">
					<span class="mr-auto grid gap-0.5">
						<span class="text-[13px] font-medium text-foreground">Scale</span>
						<span class="text-[12px] leading-[1.45] text-muted-foreground">The size of all text and controls, the editor and terminals included.</span>
						{#if scaleError}<span role="alert" class="text-[12px] text-[var(--ds-danger)]">{scaleError}</span>{/if}
					</span>
					<button type="button" class={btn()} aria-label="Smaller" disabled={!nextScale(scale, -1)} onclick={() => rescale(nextScale(scale, -1))}>−</button>
					<output class="w-12 text-center font-mono text-[13px] text-foreground">{scale}%</output>
					<button type="button" class={btn()} aria-label="Larger" disabled={!nextScale(scale, 1)} onclick={() => rescale(nextScale(scale, 1))}>+</button>
					<button type="button" class={btn('ghost')} disabled={scale === 100} onclick={() => rescale(100)}>Reset</button>
				</div>
			{:else if section.title === 'Browser access'}
				<BrowserAccess />
			{:else if section.title === 'Projects'}
				<div role="group" aria-label="New project" class="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] items-end gap-3 border-b border-[var(--ds-line)] py-3.5">
					<TextField id="project-name" label="Project name" bind:value={projectName} />
					<TextField id="project-prefix" label="Key prefix" placeholder="ANVI" bind:value={projectPrefix} />
					<button
						type="button"
						class={btn()}
						onclick={() =>
							projectCall(async () => {
								await issue.createProject({ name: projectName, prefix: projectPrefix });
								[projectName, projectPrefix] = ['', ''];
							})}>Create</button
					>
				</div>
				{#if projectMessage}<p role="alert" class="m-0 pt-3.5 font-sans text-[12px] text-[var(--ds-danger)]">{projectMessage}</p>{/if}
				<ul class="m-0 grid list-none p-0" aria-label="Projects">
					{#each projects as p (p.id)}
						{@const id = String(p.id)}
						<li class="grid gap-2 border-b border-[var(--ds-line)] py-3.5 font-sans" data-testid="project-{p.prefix}">
							<span class="text-[13px] font-medium text-foreground">{p.name} · <span class="font-mono">{p.prefix}</span></span>
							{#each p.repos as path (path)}
								<span class="flex items-center gap-3 text-[12px]">
									<span class="text-foreground">{folder(path)}</span>
									<span class="min-w-0 truncate font-mono text-muted-foreground" title={path}>{path}</span>
									<button type="button" class="{btn()} ml-auto" aria-label="Unlink {folder(path)}" onclick={() => projectCall(() => issue.unlinkProjectRepo({ path }))}
										>Unlink</button
									>
								</span>
							{:else}
								<span class="text-[12px] text-muted-foreground">No repositories yet.</span>
							{/each}
							<span class="grid grid-cols-[minmax(0,1fr)_auto] items-end gap-3">
								<SelectField
									id="link-{id}"
									label="Repository for {p.name}"
									value={linkPick[id] ?? ''}
									options={[{ value: '', label: unlinked.length ? 'Pick a repository' : 'Every repository is in a project' }, ...unlinked.map((r) => ({ value: r.path, label: `${r.name} · ${r.path}` }))]}
									onchange={(v: string) => {
										linkPick[id] = v;
									}}
								/>
								<button
									type="button"
									class={btn()}
									disabled={!linkPick[id]}
									onclick={() =>
										projectCall(async () => {
											await issue.linkProjectRepo({ projectId: p.id, path: linkPick[id] });
											linkPick[id] = '';
										})}>Link</button
								>
							</span>
						</li>
					{/each}
				</ul>
			{:else if section.title === 'Forgejo'}
				<TextField layout="row" form="settings-form" id="base-url" type="url" label="Forgejo base URL" bind:value={baseUrl} placeholder="https://forgejo.example" disabled={!loaded} />
				<TextArea layout="row" form="settings-form" id="watched" label="Watched repositories" help="owner/name, one per line." bind:value={watched} disabled={!loaded} />
				<TextField
					layout="row"
					form="settings-form"
					id="inactivity"
					type="number"
					min={0}
					max={36500}
					label="Hide PRs not updated for"
					help="Days; 0 = never."
					bind:value={inactivityDays}
					disabled={!loaded}
				/>
				<TextField
					layout="row"
					form="token-form"
					id="token"
					type="password"
					autocomplete="off"
					label="Forgejo access token (scope all)"
					help="Never logged, printed or returned."
					bind:value={token}
					disabled={!loaded}
				/>
				<div class="grid grid-cols-[minmax(0,1fr)_minmax(0,1.15fr)] items-center gap-x-8 py-3.5">
					<p class="m-0 font-sans text-[13px] text-muted-foreground"
						><span data-testid="auth" aria-live="polite">{authLine}</span>{#if authStatus?.hasToken}<span class="block text-[12px]">Sign out also revokes agents' access to Anvil.</span>{/if}<span class="block text-[12px]">Signing out removes the token from Anvil. The token itself works until you revoke it in Forgejo.</span></p
					>
					<span class="flex gap-2 justify-self-end">
						{#if authStatus?.hasToken}
							<button type="button" class={btn()} disabled={!loaded || authBusy || !sessions.loaded} onclick={signOut}>Sign out</button>
						{/if}
						<button type="submit" form="token-form" class={btn('primary')} disabled={!loaded || authBusy}>Sign in</button>
					</span>
				</div>
			{:else if section.title === 'Job logs'}
				<TextField layout="row" form="settings-form" id="log-days" type="number" min={0} max={36500} label="Keep for (days)" bind:value={logDays} disabled={!loaded} />
				<TextField layout="row" form="settings-form" id="log-mb" type="number" min={0} max={1000000} label="Keep at most (MB)" bind:value={logMb} disabled={!loaded} />
			{:else if section.title === 'AI'}
				<p class="m-0 border-b border-[var(--ds-line)] py-3.5 font-sans text-[12px] leading-[1.45] text-muted-foreground" data-testid="pi-status">
					{piUnavailable || 'pi runs with its own settings and your models from ~/.pi/agent/models.json. These are the defaults for a new chat.'}
				</p>
				<SelectField layout="row" id="ai-model" label="Model" bind:value={aiModel} options={modelOptions("pi's first model", aiModel)} disabled={!loaded || !models.length} />
				<SelectField layout="row" id="ai-thinking" label="Thinking" bind:value={aiThinking} options={levelOptions(aiLevels)} disabled={!loaded || !aiLevels.length} />
				<TextField
					layout="row"
					form="settings-form"
					id="model-calls"
					type="number"
					min={1}
					max={8}
					label="Calls at once per model"
					help="Different models run side by side. Calls to the same model beyond this wait their turn: chats, reviews and guides go ahead of pictures and briefings. Goal groups' review sessions and plan councils take turns by the same number, in a line of their own."
					bind:value={modelCalls}
					disabled={!loaded}
				/>
				<TextField
					layout="row"
					form="settings-form"
					id="review-minutes"
					type="number"
					min={1}
					max={1440}
					label="Review time limit (minutes)"
					help="How long one AI review may run before Anvil ends it: a PR's, a folder's, or a goal group's at finish. Stop ends it sooner."
					bind:value={reviewMinutes}
					disabled={!loaded}
				/>
				<TextField
					layout="row"
					form="settings-form"
					id="stall-minutes"
					type="number"
					min={1}
					max={1440}
					label="Stall limit (minutes)"
					help="How long a model call may go silent before Anvil reopens the session and types continue."
					bind:value={stallMinutes}
					disabled={!loaded}
				/>
				<SelectField
					layout="row"
					id="review-cli"
					label="Review sessions run"
					help="When a goal's group finishes, a review session reads its commits cold and reports findings. It changes nothing and runs no build."
					bind:value={reviewCli}
					options={cliOptions}
					disabled={!loaded}
				/>
				<TextField
					layout="row"
					form="settings-form"
					id="review-model"
					label="Review session model"
					help="Empty: pi runs the AI model above, Claude Code its own default."
					bind:value={reviewModel}
					placeholder="default"
					disabled={!loaded}
				/>
			{:else if section.title === 'Pair'}
				<p class="m-0 border-b border-[var(--ds-line)] py-3.5 font-sans text-[12px] leading-[1.45] text-muted-foreground" data-testid="pair-copy">
					Pair runs read-only through pi with its own model and thinking level; empty uses Settings › AI's model and thinking.
					Anvil's built-in search needs no search-server setup.
				</p>
				<SelectField layout="row" id="pair-model" label="Pair model" bind:value={pairModel} options={modelOptions("Settings › AI's model", pairModel)} disabled={!loaded || !models.length} />
				<SelectField layout="row" id="pair-thinking" label="Pair thinking" bind:value={pairThinking} options={levelOptions(pairLevels, "Settings › AI's thinking")} disabled={!loaded || !pairLevels.length} />
				<TextField
					layout="row"
					form="settings-form"
					id="pair-searches"
					type="number"
					min={0}
					max={20}
					label="Max searches per answer"
					help="0 means no web searches. At most 20."
					bind:value={pairSearches}
					disabled={!loaded}
				/>
				<TextField
					layout="row"
					form="settings-form"
					id="pair-fetches"
					type="number"
					min={0}
					max={20}
					label="Max fetches per answer"
					help="0 means no page fetches. At most 20."
					bind:value={pairFetches}
					disabled={!loaded}
				/>
			{:else if section.title === 'Briefings'}
				<SelectField layout="row" id="brief-model" label="Briefing model" bind:value={briefModel} options={modelOptions('The AI model, thinking off', briefModel)} disabled={!loaded || !models.length} />
				<SelectField layout="row" id="brief-thinking" label="Briefing thinking" bind:value={briefThinking} options={levelOptions(briefLevels)} disabled={!loaded || !briefLevels.length} />
			{:else if section.title === 'Terminals'}
				<TextField layout="row" form="settings-form" id="claude-command" label="Claude Code command" bind:value={claudeCommand} placeholder="claude" disabled={!loaded} />
				<TextField layout="row" form="settings-form" id="pi-command" label="pi command" bind:value={piCommand} placeholder="pi" disabled={!loaded} />
				<div class="border-b border-[var(--ds-line)] py-3.5" role="group" aria-label="Agents">
					<p class="m-0 mb-2 font-sans text-[12px] leading-[1.45] text-muted-foreground">
						Agents take queued work in this order, one goal each, then the next in turn. An empty model runs the CLI's default.
					</p>
					{#each agents as agent, i (i)}
						<div class="flex items-center gap-2 py-1" data-testid="agent">
							<span class="w-5 text-right font-mono text-[12px] text-muted-foreground">{i + 1}</span>
							<SelectField
								id="agent-{i}-cli"
								ariaLabel="Agent {i + 1} CLI"
								compact
								value={String(agent.kind)}
								options={cliOptions}
								onchange={(v) => (agents[i].kind = Number(v) as AgentKind)}
								disabled={!loaded}
							/>
							{#if agent.kind === AgentKind.PI}
								<!-- pi's own list: a typed name pi doesn't know starts the session on pi's first model instead. -->
								<SelectField id="agent-{i}-model" ariaLabel="Agent {i + 1} model" compact bind:value={agents[i].model} options={modelOptions('default', agent.model)} disabled={!loaded} />
							{:else}
								<TextField form="settings-form" id="agent-{i}-model" label="Agent {i + 1} model" bind:value={agents[i].model} placeholder="default" disabled={!loaded} />
							{/if}
							<IconButton icon="arrow-up" label="Move agent {i + 1} up" disabled={!loaded || i === 0} onclick={() => moveAgent(i, -1)} />
							<IconButton icon="arrow-down" label="Move agent {i + 1} down" disabled={!loaded || i === agents.length - 1} onclick={() => moveAgent(i, 1)} />
							<IconButton icon="trash" label="Remove agent {i + 1}" disabled={!loaded} onclick={() => (agents = agents.filter((_, j) => j !== i))} />
						</div>
					{/each}
					<button type="button" class={btn()} disabled={!loaded} onclick={() => (agents = [...agents, { kind: AgentKind.CLAUDE, model: '' }])}>Add agent</button>
				</div>
				<SelectField
					layout="row"
					id="contact"
					label="Point of contact"
					help="This CLI's repository session answers sessions' questions in your place. You read every answer in its thread."
					value={String(contact)}
					options={contactOptions}
					onchange={(v) => {
						contact = Number(v);
						// None turns answering everything off with it: picking a CLI again starts from off.
						if (contact === AgentKind.UNSPECIFIED) contactDecides = false;
					}}
					disabled={!loaded}
				/>
				<CheckboxField
					layout="row"
					label="Point of contact answers everything"
					help="It also decides what waits on you: group plans, manual steps, corrections. A goal's interview, facts and plan stay yours. It stops only for something a person must fix. Merging stays yours unless it merges PRs."
					checked={contact !== AgentKind.UNSPECIFIED && contactDecides}
					disabled={!loaded || contact === AgentKind.UNSPECIFIED}
					onchange={() => (contactDecides = !contactDecides)}
				/>
				<CheckboxField
					layout="row"
					label="Point of contact merges PRs"
					help="It may merge a queued issue's PR once CI passed at its head, that head is the one its last group finished at, no important finding waits for a verdict and the PR isn't WIP. Not one you marked 'I merge this one'."
					checked={contact !== AgentKind.UNSPECIFIED && contactDecides && contactMerges}
					disabled={!loaded || contact === AgentKind.UNSPECIFIED || !contactDecides}
					onchange={() => (contactMerges = !contactMerges)}
				/>
				<div class="grid grid-cols-[minmax(0,1fr)_minmax(0,1.15fr)] items-center gap-x-8 py-3.5">
					<p class="m-0 font-sans text-[12px] leading-[1.45] text-muted-foreground">
						If a session's access token may have leaked, revoke them all. {LOSES_ACCESS}
						<span role="status" class="block text-foreground" data-testid="revoked">{revokeMessage}</span>
					</p>
					<button type="button" class="{btn()} justify-self-end" disabled={revokeBusy} onclick={revokeAccess}>Revoke agents' access</button>
				</div>
			{:else if section.title === 'Session tools'}
				<ul class="m-0 grid list-none gap-1 p-0 py-3.5 font-sans text-[13px]" aria-label="Session tools">
					{#each tools?.tools ?? [] as t (`${t.cli}/${t.tool}`)}
						<li data-testid="session-tool">
							<span class="font-medium text-foreground">{t.tool}</span>
							<span class="text-muted-foreground">· {t.cli === 'claude' ? 'Claude Code' : 'pi'} ·</span>
							<span data-testid="session-tool-state" class={t.state === 'failed' ? 'text-[var(--ds-danger)]' : t.state === 'installed' ? '' : 'text-muted-foreground'}
								>{t.state === 'unknown' ? 'not checked yet' : t.state}</span
							>
							{#if t.output}<pre class="mt-1 max-h-48 overflow-auto whitespace-pre-wrap rounded border border-[var(--ds-line)] p-2 text-[12px]">{t.output}</pre>{/if}
						</li>
					{/each}
				</ul>
				{#if toolsError}<p role="alert" class="m-0 text-[13px] text-[var(--ds-danger)]">{toolsError}</p>{/if}
				<span class="flex gap-2 pb-3.5">
					<button type="button" class={btn()} disabled={!tools || tools.running} onclick={() => runTools(false)}>Install missing</button>
					<button type="button" class={btn()} disabled={!tools || tools.running} onclick={() => runTools(true)}>Update</button>
					{#if tools?.running}<span class="self-center text-[13px] text-muted-foreground">Running…</span>{/if}
				</span>
			{:else if section.title === 'Code intelligence'}
				<CheckboxField
					layout="row"
					label="Show code structure in diffs"
					help="Name the function or class around each change, and offer Show whole function."
					checked={code.enabled}
					disabled={!stored}
					onchange={() => saveCode({ ...code, enabled: !code.enabled })}
				/>
				<CheckboxField
					layout="row"
					label="Show the whole function or class when it’s short"
					help="When at most 10 more lines above and below a change complete the function, method or class around it, show all of it. Collapse it on any hunk."
					checked={code.enabled && code.showScope}
					disabled={!stored || !code.enabled}
					onchange={() => saveCode({ ...code, showScope: !code.showScope })}
				/>
				<div role="group" aria-label="Languages" class="grid gap-2 py-3.5 {code.enabled ? '' : 'opacity-50'}">
					<p class="m-0 font-sans text-[13px] font-medium text-foreground">Languages</p>
					<div class="grid grid-cols-2 gap-x-6">
						{#each LANGUAGES as [id, name] (id)}
							{@const on = !code.disabledLanguages.includes(id)}
							<CheckboxField
								label={name}
								checked={on}
								disabled={!stored || !code.enabled}
								onchange={() =>
									saveCode({
										...code,
										disabledLanguages: on ? [...code.disabledLanguages, id] : code.disabledLanguages.filter((l) => l !== id)
									})}
							/>
						{/each}
					</div>
				</div>
				{#if codeMessage}<p role="alert" class="m-0 pb-3.5 font-sans text-[12px] text-[var(--ds-danger)]">{codeMessage}</p>{/if}
			{:else if section.title === 'Features'}
				{#each flags.list as f (f.id)}
					<CheckboxField
						layout="row"
						label={f.id}
						help="{f.about} Default: {f.defaultOn ? 'on' : 'off'}.{f.switched ? '' : ' Not changed.'}"
						checked={flagAsked[f.id] ?? f.on}
						disabled={f.id in flagAsked}
						onchange={(on: boolean) => switchFlag(f, on)}
					/>
				{/each}
				{#if flagMessage}<p role="alert" class="m-0 py-3.5 font-sans text-[12px] text-[var(--ds-danger)]">{flagMessage}</p>{/if}
			{:else}
				<dl class="m-0 grid grid-cols-[auto_1fr] gap-x-6 gap-y-1.5 py-3.5 font-mono text-[12px] text-muted-foreground">
					<dt>Service</dt>
					<dd class="m-0" data-testid="status">{status}</dd>
					<dt>Version</dt>
					<dd class="m-0" data-testid="version">{version}</dd>
					<dt>Events received</dt>
					<dd class="m-0 tabular" data-testid="tick">{server.tick}</dd>
				</dl>
				{#if server.streamError}<p role="alert" class="m-0 pb-3.5 font-sans text-[12px] text-[var(--ds-danger)]">Event stream stopped: {server.streamError}</p>{/if}
			{/if}
		{/snippet}
	</SettingsForm>
	</div>
</div>

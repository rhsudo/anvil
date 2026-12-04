<script lang="ts">
	import { onMount } from 'svelte';
	import { agent, auth, health, settings } from '#lib/api.ts';
	import type { Model } from '../client/anvil/v1/agent_pb.ts';
	import { ConnectError } from '@connectrpc/connect';
	import type { AuthStatus } from '../client/anvil/v1/auth_pb.ts';
	import type { CodeIntelligence, Settings } from '../client/anvil/v1/settings_pb.ts';
	import { field, label, primary, secondary } from '#lib/ui.ts';

	let status = $state('connecting…');
	let version = $state('');
	let tick = $state(0);
	let streamError = $state('');
	let baseUrl = $state('');
	let watched = $state('');
	let inactivityDays = $state(30);
	/** Job log limits; empty (or 0) keeps every log. */
	let logDays = $state<number | null>(null);
	let logMb = $state<number | null>(null);
	/** Defaults for a new chat, from the models pi lists; why pi is unavailable, if it is. */
	let models = $state<Model[]>([]);
	let piUnavailable = $state('');
	let aiModel = $state('');
	let aiThinking = $state('');
	const aiLevels = $derived(models.find((m) => m.id === aiModel)?.thinking ?? []);
	/** The model for briefings; empty uses the AI model with thinking off. */
	let briefModel = $state('');
	let briefThinking = $state('');
	const briefLevels = $derived(models.find((m) => m.id === briefModel)?.thinking ?? []);
	/** How many model calls run at once (G8). */
	let modelCalls = $state(1);
	/** The commands agent terminals start; empty runs `claude` or `pi` from PATH. */
	let claudeCommand = $state('');
	let piCommand = $state('');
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

	const authLine = $derived(
		authError ||
			(authStatus?.login
				? `Signed in as ${authStatus.login} · Forgejo ${authStatus.forgejoVersion}`
				: authStatus?.problem || (authStatus?.hasToken ? '' : 'Not signed in'))
	);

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

	async function saveToken(event: SubmitEvent) {
		event.preventDefault();
		// Kept on failure so a typo can be fixed without pasting again.
		if (await authCall(() => auth.setToken({ token }))) token = '';
	}

	onMount(() => {
		const abort = new AbortController();
		void health.check({}).then(
			(r) => ((status = r.status), (version = r.version)),
			(e: Error) => (status = `error: ${e.message}`)
		);
		void Promise.allSettled([
			settings.getSettings({}).then((r) => show(r.settings)),
			authCall(() => auth.getAuth({}))
		]).then(() => (loaded = true));
		void agent.listModels({}).then(
			(r) => ((models = r.models), (piUnavailable = r.unavailable)),
			(e: Error) => (piUnavailable = e.message)
		);
		void (async () => {
			try {
				for await (const event of health.watch({}, { signal: abort.signal })) tick = Number(event.tick);
			} catch (e) {
				if (!abort.signal.aborted) streamError = (e as Error).message;
			}
		})();
		return () => abort.abort();
	});

	function show(s: Settings | undefined) {
		stored = s;
		const c: Partial<CodeIntelligence> = s?.codeIntelligence ?? {};
		code = { enabled: c.enabled ?? true, showScope: c.showScope ?? true, disabledLanguages: [...(c.disabledLanguages ?? [])] };
		baseUrl = s?.forgejoBaseUrl ?? '';
		watched = (s?.watchedRepos ?? []).join('\n');
		inactivityDays = s?.prInactivityDays ?? 30;
		logDays = s?.jobLogs?.maxAgeDays || null;
		logMb = s?.jobLogs?.maxTotalMb || null;
		aiModel = s?.ai?.model ?? '';
		aiThinking = s?.ai?.thinking ?? '';
		briefModel = s?.briefings?.model ?? '';
		briefThinking = s?.briefings?.thinking ?? '';
		modelCalls = s?.modelCalls?.atOnce || 1;
		claudeCommand = s?.terminals?.claudeCommand ?? '';
		piCommand = s?.terminals?.piCommand ?? '';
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
					prInactivityDays: inactivityDays,
					jobLogs: { maxAgeDays: logDays || 0, maxTotalMb: logMb || 0 },
					// With no levels known (pi unavailable, or the model gone), the stored level is kept.
					ai: { model: aiModel, thinking: !aiLevels.length || aiLevels.includes(aiThinking) ? aiThinking : '' },
					briefings: { model: briefModel, thinking: !briefLevels.length || briefLevels.includes(briefThinking) ? briefThinking : '' },
					modelCalls: { atOnce: modelCalls || 1 },
					terminals: { claudeCommand, piCommand }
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

<main class="flex max-w-xl flex-col gap-8">
	<h1 class="text-[length:var(--type-page-title)] font-semibold">Settings</h1>

	<form onsubmit={save} class="flex flex-col gap-3">
		<fieldset disabled={!loaded} class="contents">
			<label for="base-url" class={label}>Forgejo base URL</label>
			<input id="base-url" type="url" class={field} bind:value={baseUrl} placeholder="https://forgejo.example" />
			<label for="watched" class={label}>Watched repositories (owner/name, one per line)</label>
			<textarea id="watched" rows="3" class={field} bind:value={watched}></textarea>
			<label for="inactivity" class={label}>Hide PRs not updated for (days, 0 = never)</label>
			<input id="inactivity" type="number" min="0" max="36500" class="{field} w-32" bind:value={inactivityDays} />
			<h2 class="mt-2 text-[length:var(--type-section-title)] font-semibold">Job logs</h2>
			<p class="text-[length:var(--type-caption)] text-muted-foreground">
				Anvil keeps each completed job's log so it is not read from Forgejo again. Leave both empty to keep every log; set either to remove the oldest first.
			</p>
			<label for="log-days" class={label}>Keep for (days)</label>
			<input id="log-days" type="number" min="0" max="36500" class="{field} w-32" bind:value={logDays} />
			<label for="log-mb" class={label}>Keep at most (MB)</label>
			<input id="log-mb" type="number" min="0" max="1000000" class="{field} w-32" bind:value={logMb} />
			<h2 class="mt-2 text-[length:var(--type-section-title)] font-semibold">AI</h2>
			<p class="text-[length:var(--type-caption)] text-muted-foreground" data-testid="pi-status">
				{piUnavailable || 'pi runs with its own settings and your models from ~/.pi/agent/models.json. These are the defaults for a new chat.'}
			</p>
			<label for="ai-model" class={label}>Model</label>
			<select id="ai-model" class={field} bind:value={aiModel} disabled={!models.length}>
				<option value="">pi's first model</option>
				<!-- A stored model pi no longer lists stays as it is, rather than turning into the default on the next save. -->
				{#if aiModel && models.length && !models.some((m) => m.id === aiModel)}<option value={aiModel}>{aiModel} · not in models.json</option>{/if}
				{#each models as m (m.id)}<option value={m.id}>{m.name} · {m.id}</option>{/each}
			</select>
			<label for="ai-thinking" class={label}>Thinking</label>
			<select id="ai-thinking" class="{field} w-40" bind:value={aiThinking} disabled={!aiLevels.length}>
				<option value="">Lowest</option>
				{#each aiLevels as l (l)}<option value={l}>{l}</option>{/each}
			</select>
			<label for="model-calls" class={label}>Calls at once per model</label>
			<input id="model-calls" type="number" min="1" max="8" class="{field} w-32" bind:value={modelCalls} />
			<p class="text-[length:var(--type-caption)] text-muted-foreground">
				Different models run side by side. Calls to the same model beyond this wait their turn: chats, reviews and guides
				go ahead of pictures and briefings.
			</p>
			<h2 class="mt-2 text-[length:var(--type-section-title)] font-semibold">Briefings</h2>
			<p class="text-[length:var(--type-caption)] text-muted-foreground">
				Briefings are written only when you ask: Brief all on the queue, or Brief on a row.
			</p>
			<label for="brief-model" class={label}>Briefing model</label>
			<select id="brief-model" class={field} bind:value={briefModel} disabled={!models.length}>
				<option value="">The AI model, thinking off</option>
				<!-- A stored model pi no longer lists stays as it is, rather than turning into the default on the next save. -->
				{#if briefModel && models.length && !models.some((m) => m.id === briefModel)}<option value={briefModel}>{briefModel} · not in models.json</option>{/if}
				{#each models as m (m.id)}<option value={m.id}>{m.name} · {m.id}</option>{/each}
			</select>
			<label for="brief-thinking" class={label}>Briefing thinking</label>
			<select id="brief-thinking" class="{field} w-40" bind:value={briefThinking} disabled={!briefLevels.length}>
				<option value="">Lowest</option>
				{#each briefLevels as l (l)}<option value={l}>{l}</option>{/each}
			</select>
			<h2 class="mt-2 text-[length:var(--type-section-title)] font-semibold">Terminals</h2>
			<p class="text-[length:var(--type-caption)] text-muted-foreground">
				What a Claude Code or pi session in the Local tab runs, as a command line. Empty runs <code>claude</code> or <code>pi</code> from your PATH. A Shell session runs your login shell.
			</p>
			<label for="claude-command" class={label}>Claude Code command</label>
			<input id="claude-command" class={field} bind:value={claudeCommand} placeholder="claude" />
			<label for="pi-command" class={label}>pi command</label>
			<input id="pi-command" class={field} bind:value={piCommand} placeholder="pi" />
			<div class="flex items-center gap-3">
				<button type="submit" class={primary}>Save</button>
				<span role="status" class="text-[length:var(--type-control)] text-muted-foreground">{saveMessage}</span>
			</div>
		</fieldset>
	</form>

	<section class="flex flex-col gap-3" aria-labelledby="code-intelligence-title">
		<h2 id="code-intelligence-title" class="text-[length:var(--type-section-title)] font-semibold">Code intelligence</h2>
		<fieldset disabled={!stored} class="contents">
			<label class="flex items-start gap-2">
				<input type="checkbox" class="mt-1" checked={code.enabled} onchange={() => saveCode({ ...code, enabled: !code.enabled })} />
				<span class="flex flex-col">
					<span class={label}>Show code structure in diffs</span>
					<span class="text-[length:var(--type-caption)] text-muted-foreground"
						>Name the function or class around each change, and offer Show whole function.</span
					>
				</span>
			</label>
			<label class="flex items-start gap-2">
				<input
					type="checkbox"
					class="mt-1"
					checked={code.enabled && code.showScope}
					disabled={!code.enabled}
					onchange={() => saveCode({ ...code, showScope: !code.showScope })}
				/>
				<span class="flex flex-col">
					<span class={label}>Show the whole function or class when it’s short</span>
					<span class="text-[length:var(--type-caption)] text-muted-foreground"
						>When at most 10 more lines above and below a change complete the function, method or class around it, show
						all of it. Collapse it on any hunk.</span
					>
				</span>
			</label>
			<div role="group" aria-label="Languages" class="flex flex-col gap-1 {code.enabled ? '' : 'opacity-50'}">
				<p class="text-[length:var(--type-caption)] text-muted-foreground">Languages</p>
				<ul class="grid grid-cols-2 gap-x-6 gap-y-1">
					{#each LANGUAGES as [id, name] (id)}
						{@const on = !code.disabledLanguages.includes(id)}
						<li>
							<label class="flex items-center gap-2 text-[length:var(--type-control)]">
								<input
									type="checkbox"
									checked={on}
									disabled={!code.enabled}
									aria-label="Code structure for {name}"
									onchange={() =>
										saveCode({
											...code,
											disabledLanguages: on ? [...code.disabledLanguages, id] : code.disabledLanguages.filter((l) => l !== id)
										})}
								/>
								{name}
							</label>
						</li>
					{/each}
				</ul>
			</div>
			{#if codeMessage}<p role="alert" class="text-[length:var(--type-control)] text-destructive">{codeMessage}</p>{/if}
		</fieldset>
	</section>

	<form onsubmit={saveToken} class="flex flex-col gap-3">
		<fieldset disabled={!loaded} class="contents">
			<label for="token" class={label}>Forgejo access token (scope all)</label>
			<input id="token" type="password" autocomplete="off" class={field} bind:value={token} />
			<div class="flex items-center gap-3">
				<button type="submit" class={primary} disabled={authBusy}>Sign in</button>
				{#if authStatus?.hasToken}
					<button type="button" class={secondary} disabled={authBusy} onclick={() => authCall(() => auth.clearToken({}))}>Sign out</button>
				{/if}
			</div>
			<p data-testid="auth" aria-live="polite" class="text-[length:var(--type-control)] text-muted-foreground">{authLine}</p>
		</fieldset>
	</form>

	<dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-[length:var(--type-caption)] text-muted-foreground">
		<dt>Service</dt>
		<dd data-testid="status">{status}</dd>
		<dt>Version</dt>
		<dd data-testid="version">{version}</dd>
		<dt>Events received</dt>
		<dd data-testid="tick" class="tabular">{tick}</dd>
	</dl>
	{#if streamError}<p role="alert" class="text-destructive">Event stream stopped: {streamError}</p>{/if}
</main>

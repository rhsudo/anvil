<script lang="ts">
	// Settings on a computer: the sections in an inner sidebar, one open at a time. All behaviour is the page's class.
	import Title from '#lib/Title.svelte';
	import { resolve } from '$app/paths';
	import { ai as models } from '#lib/ai.svelte.ts';
	import { nextScale } from '#lib/appScale.ts';
	import { server } from '#lib/health.svelte.ts';
	import { sessions } from '#lib/terminals.svelte.ts';
	import { btn, CheckboxField, IconButton, navItem, press, SelectField, SettingsForm, TextArea, TextField, Toolbar, toolbarSub } from '@anvil/design-system';
	import type { SettingsSection } from '@anvil/design-system';
	import { AgentKind } from '../../client/anvil/v1/settings_pb.ts';
	import { levelOptions, levelsOf, modelOptions } from './ai.svelte.ts';
	import type { Setting } from './setting.svelte.ts';
	import DesktopAccess from './DesktopAccess.svelte';
	import DesktopNotifications from './DesktopNotifications.svelte';
	import { slug, type SettingsPage } from './state.svelte.ts';
	import { cliOptions, contactOptions, LOSES_ACCESS } from './terminals.svelte.ts';

	let { page }: { page: SettingsPage } = $props();
	// The classes outlive every change of what the page shows.
	// svelte-ignore state_referenced_locally
	const { ai, appearance, briefings, code, features, forgejo, jobLogs, pair, projects, sessionTools: tools, terminals } = page;
	const contact = $derived(terminals.agents.value);

	const folder = (path: string) => path.split('/').filter(Boolean).pop() ?? path;
	/** What every field that saves by itself is given. */
	const saves = <T,>(x: Setting<T>) => ({ error: x.error, note: x.note, disabled: !page.loaded, onchange: x.commit });
</script>

<Title page="Settings" />

<!-- The fields sit in the design system's panels, so the token can't be inside a <form>: its field and button point at
     this one by id, so Enter still submits it. -->
<form
	id="token-form"
	onsubmit={press(() => forgejo.signIn())}
	hidden
></form>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title="Settings">
		<!-- Each field says how its own save went; this says it to a screen reader, and for a field out of view. -->
		<span role="status" class={toolbarSub} data-testid="saves">{page.saves.line}</span>
	</Toolbar>
	<div class="grid min-h-0 grid-cols-[200px_minmax(0,1fr)]">
		<nav class="min-h-0 overflow-y-auto border-r border-[var(--ds-line)] p-2 pb-6" aria-label="Settings sections">
			{#each page.sections as x (x.title)}
				<a class={navItem} href="{resolve('/settings')}?section={slug(x.title)}" aria-current={x === page.current ? 'page' : undefined}>{x.title}</a>
			{/each}
		</nav>
	<SettingsForm sections={[page.current]}>
		{#snippet children(section: SettingsSection)}
			{#if page.unread}
				<p role="alert" class="m-0 py-3.5 font-sans text-[13px] text-[var(--ds-danger)]">{page.unread}</p>
			{:else if section.title === 'Adapters'}
				<ul class="m-0 grid list-none p-0" aria-label="Adapters">
					{#each page.adapters as a (a.id)}
						<li class="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-6 border-b border-[var(--ds-line)] py-3.5 font-sans" data-testid="adapter-{a.id}">
							<span class="grid gap-0.5">
								<span class="text-[13px] font-medium text-foreground">{a.name}</span>
								<span class="text-[12px] leading-[1.45] text-muted-foreground">{a.adds}</span>
								<span class="text-[12px] text-muted-foreground">{a.state}</span>
							</span>
							{#if a.section}<a class={btn()} href="{resolve('/settings')}?section={a.section}">Set up</a>{/if}
						</li>
					{/each}
				</ul>
			{:else if section.title === 'Appearance'}
				<div role="group" aria-label="Scale" class="flex items-center gap-3 py-3.5 font-sans">
					<span class="mr-auto grid gap-0.5">
						<span class="text-[13px] font-medium text-foreground">Scale</span>
						<span class="text-[12px] leading-[1.45] text-muted-foreground">The size of all text and controls, the editor and terminals included.</span>
						{#if appearance.error}<span role="alert" class="text-[12px] text-[var(--ds-danger)]">{appearance.error}</span>{/if}
					</span>
					<button type="button" class={btn()} aria-label="Smaller" disabled={!nextScale(appearance.scale, -1)} onclick={() => appearance.rescale(nextScale(appearance.scale, -1))}>−</button>
					<output class="w-12 text-center font-mono text-[13px] text-foreground">{appearance.scale}%</output>
					<button type="button" class={btn()} aria-label="Larger" disabled={!nextScale(appearance.scale, 1)} onclick={() => appearance.rescale(nextScale(appearance.scale, 1))}>+</button>
					<button type="button" class={btn('ghost')} disabled={appearance.scale === 100} onclick={() => appearance.rescale(100)}>Reset</button>
				</div>
			{:else if section.title === 'Browser access'}
				<DesktopAccess access={page.access} />
			{:else if section.title === 'Notifications'}
				<DesktopNotifications notifications={page.notifications} />
			{:else if section.title === 'Projects'}
				<div role="group" aria-label="New project" class="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] items-end gap-3 border-b border-[var(--ds-line)] py-3.5">
					<TextField id="project-name" label="Project name" bind:value={projects.name} />
					<TextField id="project-prefix" label="Key prefix" placeholder="ANVI" bind:value={projects.prefix} />
					<button type="button" class={btn()} onclick={press(projects.create)}>Create</button>
				</div>
				{#if projects.message}<p role="alert" class="m-0 pt-3.5 font-sans text-[12px] text-[var(--ds-danger)]">{projects.message}</p>{/if}
				<ul class="m-0 grid list-none p-0" aria-label="Projects">
					{#each projects.list as p (p.id)}
						{@const id = String(p.id)}
						<li class="grid gap-2 border-b border-[var(--ds-line)] py-3.5 font-sans" data-testid="project-{p.prefix}">
							<span class="text-[13px] font-medium text-foreground">{p.name} · <span class="font-mono">{p.prefix}</span></span>
							{#each p.repos as path (path)}
								<span class="flex items-center gap-3 text-[12px]">
									<span class="text-foreground">{folder(path)}</span>
									<span class="min-w-0 truncate font-mono text-muted-foreground" title={path}>{path}</span>
									<button type="button" class="{btn()} ml-auto" aria-label="Unlink {folder(path)}" onclick={press(() => projects.unlink(path))}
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
									value={projects.pick[id] ?? ''}
									options={[{ value: '', label: projects.unlinked.length ? 'Pick a repository' : 'Every repository is in a project' }, ...projects.unlinked.map((r) => ({ value: r.path, label: `${r.name} · ${r.path}` }))]}
									onchange={(v: string) => {
										projects.pick[id] = v;
									}}
								/>
								<button type="button" class={btn()} disabled={!projects.pick[id]} onclick={press(() => projects.link(p))}>Link</button>
							</span>
						</li>
					{/each}
				</ul>
			{:else if section.title === 'Forgejo'}
				<TextField layout="row" id="base-url" type="url" label="Forgejo base URL" bind:value={forgejo.address.value} placeholder="https://forgejo.example" {...saves(forgejo.address)} onchange={forgejo.saveAddress} />
				<TextArea layout="row" id="watched" label="Watched repositories" help="owner/name, one per line." bind:value={forgejo.watched.value} {...saves(forgejo.watched)} />
				<TextField
					layout="row"
					id="inactivity"
					type="number"
					min={0}
					max={36500}
					label="Hide PRs not updated for"
					help="Days; 0 = never."
					bind:value={forgejo.inactivityDays.value}
					{...saves(forgejo.inactivityDays)}
				/>
				<TextField
					layout="row"
					form="token-form"
					id="token"
					type="password"
					autocomplete="off"
					label="Forgejo access token (scope all)"
					help="Never logged, printed or returned."
					bind:value={forgejo.token}
					disabled={!page.loaded}
				/>
				<div class="grid grid-cols-[minmax(0,1fr)_minmax(0,1.15fr)] items-center gap-x-8 py-3.5">
					<p class="m-0 font-sans text-[13px] text-muted-foreground"
						><span data-testid="auth" aria-live="polite">{forgejo.line}</span>{#if forgejo.status?.hasToken}<span class="block text-[12px]">Sign out also revokes agents' access to Anvil.</span>{/if}<span class="block text-[12px]">Signing out removes the token from Anvil. The token itself works until you revoke it in Forgejo.</span></p
					>
					<span class="flex gap-2 justify-self-end">
						{#if forgejo.status?.hasToken}
							<button type="button" class={btn()} disabled={!page.loaded || forgejo.busy || !sessions.loaded} onclick={press(forgejo.signOut)}>Sign out</button>
						{/if}
						<button type="submit" form="token-form" class={btn('primary')} disabled={!page.loaded || forgejo.busy}>Sign in</button>
					</span>
				</div>
			{:else if section.title === 'Job logs'}
				<TextField layout="row" id="log-days" type="number" min={0} max={36500} label="Keep for (days)" bind:value={jobLogs.days.value} {...saves(jobLogs.days)} />
				<TextField layout="row" id="log-mb" type="number" min={0} max={1000000} label="Keep at most (MB)" bind:value={jobLogs.mb.value} {...saves(jobLogs.mb)} />
			{:else if section.title === 'AI'}
				<p class="m-0 border-b border-[var(--ds-line)] py-3.5 font-sans text-[12px] leading-[1.45] text-muted-foreground" data-testid="pi-status">
					{models.unavailable || 'pi runs with its own settings and your models from ~/.pi/agent/models.json. These are the defaults for a new chat.'}
				</p>
				<SelectField
					layout="row"
					id="ai-model"
					label="Model"
					value={ai.model.value.model}
					options={modelOptions("pi's first model", ai.model.value.model)}
					{...saves(ai.model)}
					disabled={!page.loaded || !models.models.length}
					onchange={(model: string) => ai.model.pick({ ...ai.model.value, model })}
				/>
				<SelectField
					layout="row"
					id="ai-thinking"
					label="Thinking"
					value={ai.model.value.thinking}
					options={levelOptions(levelsOf(ai.model.value.model))}
					disabled={!page.loaded || !levelsOf(ai.model.value.model).length}
					onchange={(thinking: string) => ai.model.pick({ ...ai.model.value, thinking })}
				/>
				<TextField
					layout="row"
					id="model-calls"
					type="number"
					min={1}
					max={8}
					label="Calls at once per model"
					help="Different models run side by side. Calls to the same model beyond this wait their turn: chats, reviews and guides go ahead of pictures and briefings. Goal groups' review sessions and plan councils take turns by the same number, in a line of their own."
					bind:value={ai.modelCalls.value}
					{...saves(ai.modelCalls)}
				/>
				<TextField
					layout="row"
					id="review-minutes"
					type="number"
					min={1}
					max={1440}
					label="Review time limit (minutes)"
					help="How long one AI review may run before Anvil ends it: a PR's, a folder's, or a goal group's at finish. Stop ends it sooner."
					bind:value={ai.reviewMinutes.value}
					{...saves(ai.reviewMinutes)}
				/>
				<TextField
					layout="row"
					id="stall-minutes"
					type="number"
					min={1}
					max={1440}
					label="Stall limit (minutes)"
					help="How long a model call may go silent before Anvil reopens the session and types continue."
					bind:value={ai.stallMinutes.value}
					{...saves(ai.stallMinutes)}
				/>
				<SelectField
					layout="row"
					id="review-cli"
					label="Review sessions run"
					help="When a goal's group finishes, a review session reads its commits cold and reports findings. It changes nothing and runs no build."
					value={String(ai.reviewSession.value.kind)}
					options={cliOptions}
					disabled={!page.loaded}
					onchange={(kind) => ai.reviewSession.pick({ ...ai.reviewSession.value, kind: Number(kind) })}
				/>
				<TextField
					layout="row"
					id="review-model"
					label="Review session model"
					help="Empty: pi runs the AI model above, Claude Code its own default."
					bind:value={() => ai.reviewSession.value.model, (model: string) => (ai.reviewSession.value = { ...ai.reviewSession.value, model })}
					placeholder="default"
					{...saves(ai.reviewSession)}
				/>
			{:else if section.title === 'Pair'}
				<p class="m-0 border-b border-[var(--ds-line)] py-3.5 font-sans text-[12px] leading-[1.45] text-muted-foreground" data-testid="pair-copy">
					Pair runs read-only through pi with its own model and thinking level; empty uses Settings › AI's model and thinking.
					Anvil's built-in search needs no search-server setup.
				</p>
				<SelectField
					layout="row"
					id="pair-model"
					label="Pair model"
					value={pair.model.value.model}
					options={modelOptions("Settings › AI's model", pair.model.value.model)}
					{...saves(pair.model)}
					disabled={!page.loaded || !models.models.length}
					onchange={(model: string) => pair.model.pick({ ...pair.model.value, model })}
				/>
				<SelectField
					layout="row"
					id="pair-thinking"
					label="Pair thinking"
					value={pair.model.value.thinking}
					options={levelOptions(pair.levels(), "Settings › AI's thinking")}
					disabled={!page.loaded || !pair.levels().length}
					onchange={(thinking: string) => pair.model.pick({ ...pair.model.value, thinking })}
				/>
				<TextField
					layout="row"
					id="pair-searches"
					type="number"
					min={0}
					max={20}
					label="Max searches per answer"
					help="0 means no web searches. At most 20."
					bind:value={pair.searches.value}
					{...saves(pair.searches)}
				/>
				<TextField
					layout="row"
					id="pair-fetches"
					type="number"
					min={0}
					max={20}
					label="Max fetches per answer"
					help="0 means no page fetches. At most 20."
					bind:value={pair.fetches.value}
					{...saves(pair.fetches)}
				/>
			{:else if section.title === 'Briefings'}
				<SelectField
					layout="row"
					id="brief-model"
					label="Briefing model"
					value={briefings.model.value.model}
					options={modelOptions('The AI model, thinking off', briefings.model.value.model)}
					{...saves(briefings.model)}
					disabled={!page.loaded || !models.models.length}
					onchange={(model: string) => briefings.model.pick({ ...briefings.model.value, model })}
				/>
				<SelectField
					layout="row"
					id="brief-thinking"
					label="Briefing thinking"
					value={briefings.model.value.thinking}
					options={levelOptions(levelsOf(briefings.model.value.model))}
					disabled={!page.loaded || !levelsOf(briefings.model.value.model).length}
					onchange={(thinking: string) => briefings.model.pick({ ...briefings.model.value, thinking })}
				/>
			{:else if section.title === 'Terminals'}
				<TextField layout="row" id="claude-command" label="Claude Code command" bind:value={terminals.claudeCommand.value} placeholder="claude" {...saves(terminals.claudeCommand)} />
				<TextField layout="row" id="pi-command" label="pi command" bind:value={terminals.piCommand.value} placeholder="pi" {...saves(terminals.piCommand)} />
				<div class="border-b border-[var(--ds-line)] py-3.5" role="group" aria-label="Agents">
					<p class="m-0 mb-2 font-sans text-[12px] leading-[1.45] text-muted-foreground">
						Agents take queued work in this order, one goal each, then the next in turn. An empty model runs the CLI's default.
					</p>
					{#each terminals.list as agent, i (i)}
						<div class="flex items-center gap-2 py-1" data-testid="agent">
							<span class="w-5 text-right font-mono text-[12px] text-muted-foreground">{i + 1}</span>
							<SelectField
								id="agent-{i}-cli"
								ariaLabel="Agent {i + 1} CLI"
								compact
								value={String(agent.kind)}
								options={cliOptions}
								onchange={(v) => terminals.pickCli(i, Number(v))}
								disabled={!page.loaded}
							/>
							{#if agent.kind === AgentKind.PI}
								<!-- pi's own list: a typed name pi doesn't know starts the session on pi's first model instead. -->
								<SelectField id="agent-{i}-model" ariaLabel="Agent {i + 1} model" compact value={agent.model} options={modelOptions('default', agent.model)} disabled={!page.loaded} onchange={(v: string) => terminals.pickModel(i, v)} />
							{:else}
								<TextField id="agent-{i}-model" label="Agent {i + 1} model" bind:value={() => agent.model, (v: string) => terminals.typeModel(i, v)} placeholder="default" disabled={!page.loaded} onchange={terminals.agents.commit} />
							{/if}
							<IconButton icon="arrow-up" label="Move agent {i + 1} up" disabled={!page.loaded || i === 0} onclick={() => terminals.move(i, -1)} />
							<IconButton icon="arrow-down" label="Move agent {i + 1} down" disabled={!page.loaded || i === terminals.list.length - 1} onclick={() => terminals.move(i, 1)} />
							<IconButton icon="trash" label="Remove agent {i + 1}" disabled={!page.loaded} onclick={() => terminals.remove(i)} />
						</div>
					{/each}
					<button type="button" class={btn()} disabled={!page.loaded} onclick={terminals.add}>Add agent</button>
					{#if terminals.agents.error}<p role="alert" class="m-0 mt-2 font-sans text-[12px] text-[var(--ds-danger)]">{terminals.agents.error}</p>
					{:else if terminals.agents.note}<span class="ml-3 font-sans text-[12px] text-muted-foreground">{terminals.agents.note}</span>{/if}
				</div>
				<SelectField
					layout="row"
					id="contact"
					label="Point of contact"
					help="This CLI's repository session answers sessions' questions in your place. You read every answer in its thread."
					value={String(contact.contact)}
					options={contactOptions}
					onchange={(v) => terminals.setContact(Number(v))}
					disabled={!page.loaded}
				/>
				<CheckboxField
					layout="row"
					label="Point of contact answers everything"
					help="It also decides what waits on you: group plans, manual steps, corrections. A goal's interview, facts and plan stay yours. It stops only for something a person must fix. Merging stays yours unless it merges PRs."
					checked={contact.contactDecides}
					disabled={!page.loaded || contact.contact === AgentKind.UNSPECIFIED}
					onchange={terminals.setDecides}
				/>
				<CheckboxField
					layout="row"
					label="Point of contact merges PRs"
					help="It may merge a queued issue's PR once CI passed at its head, that head is the one its last group finished at, no important finding waits for a verdict and the PR isn't WIP. Not one you marked 'I merge this one'."
					checked={contact.contactMerges}
					disabled={!page.loaded || !contact.contactDecides}
					onchange={terminals.setMerges}
				/>
				<div class="grid grid-cols-[minmax(0,1fr)_minmax(0,1.15fr)] items-center gap-x-8 py-3.5">
					<p class="m-0 font-sans text-[12px] leading-[1.45] text-muted-foreground">
						If a session's access token may have leaked, revoke them all. {LOSES_ACCESS}
						<span role="status" class="block text-foreground" data-testid="revoked">{terminals.revokeMessage}</span>
					</p>
					<button type="button" class="{btn()} justify-self-end" disabled={terminals.revokeBusy} onclick={press(terminals.revoke)}>Revoke agents' access</button>
				</div>
			{:else if section.title === 'Session tools'}
				<ul class="m-0 grid list-none gap-1 p-0 py-3.5 font-sans text-[13px]" aria-label="Session tools">
					{#each tools.now?.tools ?? [] as t (`${t.cli}/${t.tool}`)}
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
				{#if tools.error}<p role="alert" class="m-0 text-[13px] text-[var(--ds-danger)]">{tools.error}</p>{/if}
				<span class="flex gap-2 pb-3.5">
					<button type="button" class={btn()} disabled={!tools.now || tools.now.running} onclick={press(() => tools.run(false))}>Install missing</button>
					<button type="button" class={btn()} disabled={!tools.now || tools.now.running} onclick={press(() => tools.run(true))}>Update</button>
					{#if tools.now?.running}<span class="self-center text-[13px] text-muted-foreground">Running…</span>{/if}
				</span>
			{:else if section.title === 'Code intelligence'}
				<CheckboxField
					layout="row"
					label="Show code structure in diffs"
					help="Name the function or class around each change, and offer Show whole function."
					checked={code.structure.value}
					{...saves(code.structure)}
					onchange={(on: boolean) => code.structure.pick(on)}
				/>
				<CheckboxField
					layout="row"
					label="Show the whole function or class when it’s short"
					help="When at most 10 more lines above and below a change complete the function, method or class around it, show all of it. Collapse it on any hunk."
					checked={code.structure.value && code.wholeFunction.value}
					{...saves(code.wholeFunction)}
					disabled={!page.loaded || !code.structure.value}
					onchange={(on: boolean) => code.wholeFunction.pick(on)}
				/>
				<div role="group" aria-label="Languages" class="grid gap-2 py-3.5 {code.structure.value ? '' : 'opacity-50'}">
					<p class="m-0 font-sans text-[13px] font-medium text-foreground">Languages</p>
					<div class="grid grid-cols-2 gap-x-6">
						{#each code.languages as { id, name, on } (id)}
							<CheckboxField label={name} checked={on.value} {...saves(on)} disabled={!page.loaded || !code.structure.value} onchange={(v: boolean) => on.pick(v)} />
						{/each}
					</div>
				</div>
			{:else if section.title === 'Features'}
				{#each features.list as f (f.id)}
					<CheckboxField
						layout="row"
						label={f.id}
						help="{f.about} Default: {f.defaultOn ? 'on' : 'off'}.{f.switched ? '' : ' Not changed.'}"
						checked={f.on}
						disabled={f.busy}
						onchange={(on: boolean) => features.switch(f, on)}
					/>
				{/each}
				{#if features.message}<p role="alert" class="m-0 py-3.5 font-sans text-[12px] text-[var(--ds-danger)]">{features.message}</p>{/if}
			{:else}
				<dl class="m-0 grid grid-cols-[auto_1fr] gap-x-6 gap-y-1.5 py-3.5 font-mono text-[12px] text-muted-foreground">
					<dt>Service</dt>
					<dd class="m-0" data-testid="status">{page.status}</dd>
					<dt>Version</dt>
					<dd class="m-0" data-testid="version">{page.version}</dd>
					<dt>Events received</dt>
					<dd class="m-0 tabular" data-testid="tick">{server.tick}</dd>
				</dl>
				{#if server.streamError}<p role="alert" class="m-0 pb-3.5 font-sans text-[12px] text-[var(--ds-danger)]">Event stream stopped: {server.streamError}</p>{/if}
			{/if}
		{/snippet}
	</SettingsForm>
	</div>
</div>

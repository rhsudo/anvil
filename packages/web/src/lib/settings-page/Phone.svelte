<!--
	Settings on a phone: the list of sections, then each on a page of its own (`?section=…`), with the desktop's settings
	in its words. All behaviour is the page's class. A setting added to Desktop.svelte is added here too:
	e2e/phone-settings.spec.ts compares the two.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { Icon, PhoneRow, PhoneSelect, PhoneSwitch, PhoneTextField, phone, press } from '@anvil/design-system';
	import { ai as models } from '#lib/ai.svelte.ts';
	import { server } from '#lib/health.svelte.ts';
	import { sessions } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';
	import { AgentKind } from '../../client/anvil/v1/settings_pb.ts';
	import { levelOptions, levelsOf, modelOptions } from './ai.svelte.ts';
	import PhoneAccess from './PhoneAccess.svelte';
	import PhoneNotifications from './PhoneNotifications.svelte';
	import type { Setting } from './setting.svelte.ts';
	import { slug, type SectionTitle, type SettingsPage } from './state.svelte.ts';
	import { cliOptions, contactOptions, LOSES_ACCESS } from './terminals.svelte.ts';

	let { page }: { page: SettingsPage } = $props();
	// The classes outlive every change of what the page shows.
	// svelte-ignore state_referenced_locally
	const { ai, appearance, briefings, code, features, forgejo, jobLogs, pair, projects, sessionTools: tools, terminals } = page;
	const contact = $derived(terminals.agents.value);
	const section = $derived(page.named);

	// A section in neither of the first two is Anvil's, so none is left out.
	const YOU: SectionTitle[] = ['Appearance', 'Browser access', 'Notifications'];
	const AGENTS: SectionTitle[] = ['AI', 'Pair', 'Briefings', 'Terminals', 'Session tools'];
	const groups = $derived(
		(['You', 'Agents', 'Anvil'] as const)
			.map((name) => ({ name, sections: page.sections.filter(({ title }) => name === (YOU.includes(title) ? 'You' : AGENTS.includes(title) ? 'Agents' : 'Anvil')) }))
			.filter((g) => g.sections.length)
	);

	const folder = (path: string) => path.split('/').filter(Boolean).pop() ?? path;
	/** What every field that saves by itself is given. */
	const saves = <T,>(x: Setting<T>) => ({ error: x.error, note: x.note, disabled: !page.loaded, onchange: x.commit });
	const block = 'grid gap-3 border-b border-border px-4 py-3';
	const quiet = 'px-4 py-3 text-[13px] leading-[1.4] text-muted-foreground';
	const alert = 'px-4 py-3 text-[13px] leading-[1.4] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
</script>

<Title page={section?.title ?? 'Settings'} />
<!-- Each field says how its own save went; this says it to a screen reader. -->
<p role="status" class="sr-only" data-testid="saves">{page.saves.line}</p>

<!-- Each section opens at its top. -->
{#key section?.title}
	<div class="h-full overflow-y-auto pb-[max(env(safe-area-inset-bottom),24px)] font-sans text-[15px] leading-[1.5]">
		{#if !section}
			<nav aria-label="Settings sections">
				{#each groups as g (g.name)}
					<div class={phone.caption}><h2 class={phone.heading}>{g.name}</h2></div>
					<div class={phone.fields}>
						{#each g.sections as x (x.title)}
							<PhoneRow one title={x.title} href="{resolve('/settings')}?section={slug(x.title)}">
								{#snippet right()}<Icon name="chevron-right" size={22} class="text-muted-foreground" />{/snippet}
							</PhoneRow>
						{/each}
					</div>
				{/each}
			</nav>
		{:else}
			{#if 'description' in section}<p class={quiet}>{section.description}</p>{/if}
			<div class={phone.fields} data-testid="settings-section">
				{#if page.unread}
					<p role="alert" class={alert}>{page.unread}</p>
				{:else if section.title === 'Adapters'}
					<ul aria-label="Adapters">
						{#each page.adapters as a (a.id)}
							<li class={block} data-testid="adapter-{a.id}">
								<div>
									<span class={phone.fieldLabel}>{a.name}</span>
									<span class={phone.fieldHelp}>{a.adds}</span>
									<span class={phone.fieldHelp}>{a.state}</span>
								</div>
								{#if a.section}<a class={phone.btn()} href="{resolve('/settings')}?section={a.section}">Set up</a>{/if}
							</li>
						{/each}
					</ul>
				{:else if section.title === 'Appearance'}
					<PhoneSelect label="Size of text and controls" help="A terminal has its own, in its session." value={appearance.phoneSize} options={appearance.phoneSizes} onchange={appearance.setPhoneSize} />
				{:else if section.title === 'Browser access'}
					<PhoneAccess access={page.access} />
				{:else if section.title === 'Notifications'}
					<PhoneNotifications notifications={page.notifications} />
				{:else if section.title === 'Projects'}
					<ul aria-label="Projects">
						{#each projects.list as p (p.id)}
							{@const id = String(p.id)}
							<li class="border-b border-border" data-testid="project-{p.prefix}">
								<div class={phone.caption}><h2 class={phone.heading}>{p.name} · <span class="font-mono">{p.prefix}</span></h2></div>
								{#each p.repos as path (path)}
									<div class={phone.field()}>
										<span class={phone.fieldText}>
											<span class={phone.fieldLabel}>{folder(path)}</span>
											<span class={phone.fieldHelp}>{path}</span>
										</span>
										<button type="button" class={phone.btn('default', true)} aria-label="Unlink {folder(path)}" onclick={press(() => projects.unlink(path))}>Unlink</button>
									</div>
								{:else}
									<p class={quiet}>No repositories yet.</p>
								{/each}
								<PhoneSelect
									id="link-{id}"
									label="Repository for {p.name}"
									value={projects.pick[id] ?? ''}
									options={[{ value: '', label: projects.unlinked.length ? 'Pick a repository' : 'Every repository is in a project' }, ...projects.unlinked.map((r) => ({ value: r.path, label: `${r.name} · ${r.path}` }))]}
									onchange={(v: string) => {
										projects.pick[id] = v;
									}}
								/>
								<div class="px-4 py-3"><button type="button" class="{phone.btn()} w-full" disabled={!projects.pick[id]} onclick={press(() => projects.link(p))}>Link</button></div>
							</li>
						{/each}
					</ul>
					<div role="group" aria-label="New project">
						<div class={phone.caption}><h2 class={phone.heading}>New project</h2></div>
						<PhoneTextField literal id="project-name" label="Project name" bind:value={projects.name} />
						<PhoneTextField literal id="project-prefix" label="Key prefix" placeholder="ANVI" bind:value={projects.prefix} />
						{#if projects.message}<p role="alert" class={alert}>{projects.message}</p>{/if}
						<div class="px-4 py-3"><button type="button" class="{phone.btn()} w-full" onclick={press(projects.create)}>Create</button></div>
					</div>
				{:else if section.title === 'Forgejo'}
					<PhoneTextField literal id="base-url" type="url" label="Forgejo base URL" bind:value={forgejo.address.value} placeholder="https://forgejo.example" {...saves(forgejo.address)} onchange={forgejo.saveAddress} />
					<PhoneTextField literal multiline id="watched" label="Watched repositories" help="owner/name, one per line." bind:value={forgejo.watched.value} {...saves(forgejo.watched)} />
					<PhoneTextField id="inactivity" inputmode="numeric" label="Hide PRs not updated for" help="Days; 0 = never." bind:value={forgejo.inactivityDays.value} {...saves(forgejo.inactivityDays)} />
					<form
						onsubmit={press(() => forgejo.signIn())}
					>
						<PhoneTextField id="token" type="password" autocomplete="off" label="Forgejo access token (scope all)" help="Never logged, printed or returned." bind:value={forgejo.token} disabled={!page.loaded} />
						<div class={block}>
							<p class="text-[13px] leading-[1.4] text-muted-foreground">
								<span class="[overflow-wrap:anywhere]" data-testid="auth" aria-live="polite">{forgejo.line}</span>
								{#if forgejo.status?.hasToken}<span class="block">Sign out also revokes agents' access to Anvil.</span>{/if}
								<span class="block">Signing out removes the token from Anvil. The token itself works until you revoke it in Forgejo.</span>
							</p>
							<div class={phone.btns}>
								{#if forgejo.status?.hasToken}<button type="button" class={phone.btn()} disabled={!page.loaded || forgejo.busy || !sessions.loaded} onclick={press(forgejo.signOut)}>Sign out</button>{/if}
								<button type="submit" class={phone.btn('primary')} disabled={!page.loaded || forgejo.busy}>Sign in</button>
							</div>
						</div>
					</form>
				{:else if section.title === 'Job logs'}
					<PhoneTextField id="log-days" inputmode="numeric" label="Keep for (days)" bind:value={jobLogs.days.value} {...saves(jobLogs.days)} />
					<PhoneTextField id="log-mb" inputmode="numeric" label="Keep at most (MB)" bind:value={jobLogs.mb.value} {...saves(jobLogs.mb)} />
				{:else if section.title === 'AI'}
					<p class="{quiet} border-b border-border" data-testid="pi-status">
						{models.unavailable || 'pi runs with its own settings and your models from ~/.pi/agent/models.json. These are the defaults for a new chat.'}
					</p>
					<PhoneSelect
						id="ai-model"
						label="Model"
						value={ai.model.value.model}
						options={modelOptions("pi's first model", ai.model.value.model)}
						{...saves(ai.model)}
						disabled={!page.loaded || !models.models.length}
						onchange={(model: string) => ai.model.pick({ ...ai.model.value, model })}
					/>
					<PhoneSelect
						id="ai-thinking"
						label="Thinking"
						value={ai.model.value.thinking}
						options={levelOptions(levelsOf(ai.model.value.model))}
						disabled={!page.loaded || !levelsOf(ai.model.value.model).length}
						onchange={(thinking: string) => ai.model.pick({ ...ai.model.value, thinking })}
					/>
					<PhoneTextField
						id="model-calls"
						inputmode="numeric"
						label="Calls at once per model"
						help="Different models run side by side. Calls to the same model beyond this wait their turn: chats, reviews and guides go ahead of pictures and briefings. Goal groups' review sessions and plan councils take turns by the same number, in a line of their own."
						bind:value={ai.modelCalls.value}
						{...saves(ai.modelCalls)}
					/>
					<PhoneTextField
						id="review-minutes"
						inputmode="numeric"
						label="Review time limit (minutes)"
						help="How long one AI review may run before Anvil ends it: a PR's, a folder's, or a goal group's at finish. Stop ends it sooner."
						bind:value={ai.reviewMinutes.value}
						{...saves(ai.reviewMinutes)}
					/>
					<PhoneTextField
						id="stall-minutes"
						inputmode="numeric"
						label="Stall limit (minutes)"
						help="How long a model call may go silent before Anvil reopens the session and types continue."
						bind:value={ai.stallMinutes.value}
						{...saves(ai.stallMinutes)}
					/>
					<PhoneSelect
						id="review-cli"
						label="Review sessions run"
						help="When a goal's group finishes, a review session reads its commits cold and reports findings. It changes nothing and runs no build."
						value={String(ai.reviewSession.value.kind)}
						options={cliOptions}
						disabled={!page.loaded}
						onchange={(kind: string) => ai.reviewSession.pick({ ...ai.reviewSession.value, kind: Number(kind) })}
					/>
					<PhoneTextField
						literal
						id="review-model"
						label="Review session model"
						help="Empty: pi runs the AI model above, Claude Code its own default."
						bind:value={() => ai.reviewSession.value.model, (model: string) => (ai.reviewSession.value = { ...ai.reviewSession.value, model })}
						placeholder="default"
						{...saves(ai.reviewSession)}
					/>
				{:else if section.title === 'Pair'}
					<PhoneSelect
						id="pair-model"
						label="Pair model"
						value={pair.model.value.model}
						options={modelOptions("Settings › AI's model", pair.model.value.model)}
						{...saves(pair.model)}
						disabled={!page.loaded || !models.models.length}
						onchange={(model: string) => pair.model.pick({ ...pair.model.value, model })}
					/>
					<PhoneSelect
						id="pair-thinking"
						label="Pair thinking"
						value={pair.model.value.thinking}
						options={levelOptions(pair.levels(), "Settings › AI's thinking")}
						disabled={!page.loaded || !pair.levels().length}
						onchange={(thinking: string) => pair.model.pick({ ...pair.model.value, thinking })}
					/>
					<PhoneTextField id="pair-searches" inputmode="numeric" label="Max searches per answer" help="0 means no web searches. At most 20." bind:value={pair.searches.value} {...saves(pair.searches)} />
					<PhoneTextField id="pair-fetches" inputmode="numeric" label="Max fetches per answer" help="0 means no page fetches. At most 20." bind:value={pair.fetches.value} {...saves(pair.fetches)} />
				{:else if section.title === 'Briefings'}
					<PhoneSelect
						id="brief-model"
						label="Briefing model"
						value={briefings.model.value.model}
						options={modelOptions('The AI model, thinking off', briefings.model.value.model)}
						{...saves(briefings.model)}
						disabled={!page.loaded || !models.models.length}
						onchange={(model: string) => briefings.model.pick({ ...briefings.model.value, model })}
					/>
					<PhoneSelect
						id="brief-thinking"
						label="Briefing thinking"
						value={briefings.model.value.thinking}
						options={levelOptions(levelsOf(briefings.model.value.model))}
						disabled={!page.loaded || !levelsOf(briefings.model.value.model).length}
						onchange={(thinking: string) => briefings.model.pick({ ...briefings.model.value, thinking })}
					/>
				{:else if section.title === 'Terminals'}
					<PhoneTextField literal id="claude-command" label="Claude Code command" bind:value={terminals.claudeCommand.value} placeholder="claude" {...saves(terminals.claudeCommand)} />
					<PhoneTextField literal id="pi-command" label="pi command" bind:value={terminals.piCommand.value} placeholder="pi" {...saves(terminals.piCommand)} />
					<div role="group" aria-label="Agents">
						<div class={phone.caption}><h2 class={phone.heading}>Agents, in turn</h2></div>
						<p class="{quiet} border-b border-border pt-0">Agents take queued work in this order, one goal each, then the next in turn. An empty model runs the CLI's default.</p>
						{#each terminals.list as agent, i (i)}
							<div data-testid="agent">
								<PhoneSelect id="agent-{i}-cli" label="Agent {i + 1} CLI" value={String(agent.kind)} options={cliOptions} onchange={(v: string) => terminals.pickCli(i, Number(v))} disabled={!page.loaded} />
								{#if agent.kind === AgentKind.PI}
									<!-- pi's own list: a typed name pi doesn't know starts the session on pi's first model instead. -->
									<PhoneSelect id="agent-{i}-model" label="Agent {i + 1} model" value={agent.model} options={modelOptions('default', agent.model)} disabled={!page.loaded} onchange={(v: string) => terminals.pickModel(i, v)} />
								{:else}
									<PhoneTextField literal id="agent-{i}-model" label="Agent {i + 1} model" bind:value={() => agent.model, (v: string) => terminals.typeModel(i, v)} placeholder="default" disabled={!page.loaded} onchange={terminals.agents.commit} />
								{/if}
								<div class="flex justify-end gap-1 border-b border-border px-1.5 py-1">
									<button type="button" class={phone.iconBtn} aria-label="Move agent {i + 1} up" disabled={!page.loaded || i === 0} onclick={() => terminals.move(i, -1)}><Icon name="arrow-up" size={22} /></button>
									<button type="button" class={phone.iconBtn} aria-label="Move agent {i + 1} down" disabled={!page.loaded || i === terminals.list.length - 1} onclick={() => terminals.move(i, 1)}><Icon name="arrow-down" size={22} /></button>
									<button type="button" class={phone.iconBtn} aria-label="Remove agent {i + 1}" disabled={!page.loaded} onclick={() => terminals.remove(i)}><Icon name="trash" size={22} /></button>
								</div>
							</div>
						{/each}
						<div class={block}>
							<button type="button" class={phone.btn()} disabled={!page.loaded} onclick={terminals.add}>Add agent</button>
							{#if terminals.agents.error}<p role="alert" class={phone.fieldError}>{terminals.agents.error}</p>
							{:else if terminals.agents.note}<p class={phone.fieldHelp}>{terminals.agents.note}</p>{/if}
						</div>
					</div>
					<PhoneSelect
						id="contact"
						label="Point of contact"
						help="This CLI's repository session answers sessions' questions in your place. You read every answer in its thread."
						value={String(contact.contact)}
						options={contactOptions}
						onchange={(v: string) => terminals.setContact(Number(v))}
						disabled={!page.loaded}
					/>
					<PhoneSwitch
						label="Point of contact answers everything"
						help="It also decides what waits on you: group plans, manual steps, corrections. A goal's interview, facts and plan stay yours. It stops only for something a person must fix. Merging stays yours unless it merges PRs."
						checked={contact.contactDecides}
						disabled={!page.loaded || contact.contact === AgentKind.UNSPECIFIED}
						onchange={terminals.setDecides}
					/>
					<PhoneSwitch
						label="Point of contact merges PRs"
						help="It may merge a queued issue's PR once CI passed at its head, that head is the one its last group finished at, no important finding waits for a verdict and the PR isn't WIP. Not one you marked 'I merge this one'."
						checked={contact.contactMerges}
						disabled={!page.loaded || !contact.contactDecides}
						onchange={terminals.setMerges}
					/>
					<div class={block}>
						<p class={phone.fieldHelp}>If a session's access token may have leaked, revoke them all. {LOSES_ACCESS}</p>
						<button type="button" class={phone.btn('danger')} disabled={terminals.revokeBusy} onclick={press(terminals.revoke)}>Revoke agents' access</button>
						<p role="status" class="text-[13px]" data-testid="revoked">{terminals.revokeMessage}</p>
					</div>
				{:else if section.title === 'Session tools'}
					<ul aria-label="Session tools">
						{#each tools.now?.tools ?? [] as t (`${t.cli}/${t.tool}`)}
							<li class="border-b border-border px-4 py-3" data-testid="session-tool">
								<span class={phone.fieldLabel}>{t.tool}</span>
								<span class="text-[13px] text-muted-foreground"
									>{t.cli === 'claude' ? 'Claude Code' : 'pi'} · <span data-testid="session-tool-state" class={t.state === 'failed' ? 'text-[var(--ds-danger)]' : ''}>{t.state === 'unknown' ? 'not checked yet' : t.state}</span></span
								>
								{#if t.output}<pre class="mt-1 max-h-48 overflow-auto whitespace-pre-wrap rounded border border-border p-2 text-[12px]">{t.output}</pre>{/if}
							</li>
						{/each}
					</ul>
					{#if tools.error}<p role="alert" class={alert}>{tools.error}</p>{/if}
					<div class={block}>
						<div class={phone.btns}>
							<button type="button" class={phone.btn()} disabled={!tools.now || tools.now.running} onclick={press(() => tools.run(false))}>Install missing</button>
							<button type="button" class={phone.btn()} disabled={!tools.now || tools.now.running} onclick={press(() => tools.run(true))}>Update</button>
						</div>
						{#if tools.now?.running}<p class={phone.fieldHelp}>Running…</p>{/if}
					</div>
				{:else if section.title === 'Code intelligence'}
					<PhoneSwitch
						label="Show code structure in diffs"
						help="Name the function or class around each change, and offer Show whole function."
						checked={code.structure.value}
						{...saves(code.structure)}
						onchange={(on: boolean) => code.structure.pick(on)}
					/>
					<PhoneSwitch
						label="Show the whole function or class when it’s short"
						help="When at most 10 more lines above and below a change complete the function, method or class around it, show all of it. Collapse it on any hunk."
						checked={code.structure.value && code.wholeFunction.value}
						{...saves(code.wholeFunction)}
						disabled={!page.loaded || !code.structure.value}
						onchange={(on: boolean) => code.wholeFunction.pick(on)}
					/>
					<div role="group" aria-label="Languages">
						<div class={phone.caption}><h2 class={phone.heading}>Languages</h2></div>
						{#each code.languages as { id, name, on } (id)}
							<PhoneSwitch label={name} checked={on.value} {...saves(on)} disabled={!page.loaded || !code.structure.value} onchange={(v: boolean) => on.pick(v)} />
						{/each}
					</div>
				{:else if section.title === 'Features'}
					{#each features.list as f (f.id)}
						<PhoneSwitch
							label={f.id}
							help="{f.about} Default: {f.defaultOn ? 'on' : 'off'}.{f.switched ? '' : ' Not changed.'}"
							checked={f.on}
							disabled={f.busy}
							onchange={(on: boolean) => features.switch(f, on)}
						/>
					{/each}
					{#if features.message}<p role="alert" class={alert}>{features.message}</p>{/if}
				{:else}
					<dl>
						{#each [['Service', 'status', page.status], ['Version', 'version', page.version], ['Events received', 'tick', String(server.tick)]] as [name, id, value] (id)}
							<div class="{phone.field()} justify-between">
								<dt class={phone.fieldLabel}>{name}</dt>
								<dd class="min-w-0 font-mono text-[13px] text-muted-foreground [overflow-wrap:anywhere]" data-testid={id}>{value}</dd>
							</div>
						{/each}
					</dl>
					{#if server.streamError}<p role="alert" class={alert}>Event stream stopped: {server.streamError}</p>{/if}
				{/if}
			</div>
		{/if}
	</div>
{/key}

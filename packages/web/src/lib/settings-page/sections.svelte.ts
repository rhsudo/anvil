// The smaller sections of Settings, a class each: Appearance, Projects, Job logs, Session tools, Code intelligence and
// Features.
import { ConnectError } from '@connectrpc/connect';
import { issue, local, settings } from '#lib/api.ts';
import { PHONE_SCALES, savedScale, setScale } from '#lib/appScale.ts';
import { applyFlags, flags } from '#lib/flags.svelte.ts';
import { phoneScale, setPhoneScale } from '#lib/phone.svelte.ts';
import type { Project } from '../../client/anvil/v1/issue_pb.ts';
import type { LocalRepo } from '../../client/anvil/v1/local_pb.ts';
import type { FlagState, WatchSessionToolsResponse } from '../../client/anvil/v1/settings_pb.ts';
import { Setting, whole, type Saves } from './setting.svelte.ts';

export class Appearance {
	/** On a phone: the size of its text and controls, in percent, for a select. */
	readonly phoneSizes = PHONE_SCALES.map((n) => ({ value: String(n), label: `${n}%` }));
	get phoneSize() {
		return String(phoneScale.now);
	}
	setPhoneSize = (to: string) => setPhoneScale(Number(to));

	scale = $state(savedScale());
	error = $state('');

	async rescale(to: number | undefined) {
		if (!to) return;
		try {
			await setScale(to);
			this.scale = to;
			this.error = '';
		} catch (e) {
			this.error = `Not changed: ${e instanceof Error ? e.message : String(e)}`;
		}
	}
}

/** Anvil's own projects, saved by each action. The server checks every prefix and link. */
export class Projects {
	list = $state<Project[]>([]);
	#repos = $state<LocalRepo[]>([]);
	name = $state('');
	prefix = $state('');
	message = $state('');
	/** The repository picked to link, by project id. */
	pick = $state<Record<string, string>>({});
	readonly unlinked = $derived(this.#repos.filter((r) => !this.list.some((p) => p.repos.includes(r.path))));

	/** Runs one action; its refusal is the server's words. Then reads the projects and repositories again. */
	async #call(action: () => Promise<unknown>) {
		this.message = '';
		try {
			await action();
		} catch (e) {
			this.message = ConnectError.from(e).rawMessage;
		}
		try {
			const [p, l] = await Promise.all([issue.listAnvilProjects({}), local.getLocal({})]);
			[this.list, this.#repos] = [p.projects, l.repos];
		} catch (e) {
			this.message ||= ConnectError.from(e).rawMessage;
		}
	}

	load = () => this.#call(async () => {});
	create = () =>
		this.#call(async () => {
			await issue.createProject({ name: this.name, prefix: this.prefix });
			[this.name, this.prefix] = ['', ''];
		});
	unlink = (path: string) => this.#call(() => issue.unlinkProjectRepo({ path }));
	link = (project: Project) =>
		this.#call(async () => {
			const id = String(project.id);
			await issue.linkProjectRepo({ projectId: project.id, path: this.pick[id] });
			this.pick[id] = '';
		});
}

/** Empty (or 0) keeps every log. */
export class JobLogs {
	readonly days: Setting<string>;
	readonly mb: Setting<string>;
	readonly settings;

	constructor(saves: Saves) {
		const shown = (n?: number) => (n ? String(n) : '');
		this.days = new Setting(saves, { read: (s) => shown(s.jobLogs?.maxAgeDays), change: (n) => ({ case: 'jobLogDays', value: whole(n, 0) }) });
		this.mb = new Setting(saves, { read: (s) => shown(s.jobLogs?.maxTotalMb), change: (n) => ({ case: 'jobLogMb', value: whole(n, 0) }) });
		this.settings = [this.days, this.mb];
	}
}

export class SessionTools {
	now = $state<WatchSessionToolsResponse>();
	error = $state('');

	/** The tools' states, live until `signal`: each open stream holds one of the browser's six connections. */
	async watch(signal: AbortSignal) {
		while (!signal.aborted) {
			try {
				for await (const r of settings.watchSessionTools({}, { signal })) this.now = r;
			} catch (e) {
				if (signal.aborted) return;
				this.error = ConnectError.from(e).rawMessage;
			}
			await new Promise((r) => setTimeout(r, 2000));
		}
	}

	async run(update: boolean) {
		this.error = '';
		try {
			await settings.runSessionTools({ update });
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		}
	}
}

// The grammars Anvil bundles (crates/core syntax_scope), by the names Settings stores.
const LANGUAGES = [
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

export class Code {
	readonly structure: Setting<boolean>;
	readonly wholeFunction: Setting<boolean>;
	readonly languages: { id: string; name: string; on: Setting<boolean> }[];
	readonly settings;

	constructor(saves: Saves) {
		this.structure = new Setting(saves, { picked: true, read: (s) => s.codeIntelligence?.enabled ?? true, change: (value) => ({ case: 'codeStructure', value }) });
		this.wholeFunction = new Setting(saves, { picked: true, read: (s) => s.codeIntelligence?.showScope ?? true, change: (value) => ({ case: 'wholeFunction', value }) });
		this.languages = LANGUAGES.map(([id, name]) => ({
			id,
			name,
			on: new Setting(saves, {
				picked: true,
				read: (s) => !s.codeIntelligence?.disabledLanguages.includes(id),
				change: (on) => ({ case: 'language', value: { language: id, on } })
			})
		}));
		this.settings = [this.structure, this.wholeFunction, ...this.languages.map((l) => l.on)];
	}
}

/** A switch shows what was asked until the server answers, then its word. */
export class Features {
	#asked = $state<Record<string, boolean>>({});
	message = $state('');

	get list() {
		return flags.list.map((f) => ({ ...f, on: this.#asked[f.id] ?? f.on, busy: f.id in this.#asked }));
	}

	async switch(f: Pick<FlagState, 'id' | 'flag'>, on: boolean) {
		this.#asked[f.id] = on;
		this.message = '';
		try {
			applyFlags((await settings.setFlag({ flag: f.flag, on })).flags);
		} catch (e) {
			this.message = `Not saved: ${ConnectError.from(e).rawMessage}`;
		} finally {
			delete this.#asked[f.id];
		}
	}
}

// The offer to copy the reader's Custom Endpoint models from the VS Code on Anvil's machine, made once; the command
// stays. Keys are not in what Anvil's server answers: the reader types each again, into VS Code's own secret store. Type
// imports only, so its test runs without monaco.
import type { INotificationService } from '@codingame/monaco-vscode-api/vscode/vs/platform/notification/common/notification.service';
import type { IQuickInputService } from '@codingame/monaco-vscode-api/vscode/vs/platform/quickinput/common/quickInput.service';
import type { ILanguageModelsService } from '@codingame/monaco-vscode-api/vscode/vs/workbench/contrib/chat/common/languageModels.service';
import type { UserData } from '../user-data.ts';

const VENDOR = 'customendpoint';
/** In the user data, not the browser: the offer was answered, whichever browser it is. */
const OFFERED = '/vscode-models-offered';

export type VsCodeModelGroup = { name: string; configuration: Record<string, unknown>; hasKey: boolean; hasHeaders: boolean };

type Parts = {
	/** VS Code's groups, as Anvil's server reads them. */
	list: () => Promise<VsCodeModelGroup[]>;
	/** The names of the groups the workbench has. */
	mine: () => readonly { name: string; vendor: string }[];
	models: Pick<ILanguageModelsService, 'addLanguageModelsProviderGroup'>;
	data: Pick<UserData, 'stat' | 'write'>;
	notifications: Pick<INotificationService, 'info' | 'error' | 'prompt'>;
	input: Pick<IQuickInputService, 'input'>;
	/** VS Code's `Severity.Info`. */
	info: Parameters<INotificationService['prompt']>[0];
};

export function vsCodeModels({ list, mine, models, data, notifications, input, info }: Parts) {
	const fresh = async () => {
		const have = new Set(mine().flatMap((g) => (g.vendor === VENDOR ? [g.name] : [])));
		return (await list()).filter((g) => !have.has(g.name));
	};

	/** Whether it worked: a failure is shown here. */
	async function copy(): Promise<boolean> {
		try {
			const groups = await fresh();
			if (!groups.length) {
				notifications.info('VS Code has no Custom Endpoint models that are not here already.');
				return true;
			}
			const without: string[] = [];
			for (const { name, configuration, hasKey } of groups) {
				const apiKey = hasKey
					? await input.input({ title: `API key for "${name}"`, prompt: 'Its models are copied without the key: type or paste it. Escape copies them without one.', password: true, ignoreFocusLost: true })
					: undefined;
				if (hasKey && !apiKey) without.push(name);
				await models.addLanguageModelsProviderGroup(name, VENDOR, { ...(apiKey && { apiKey }), ...configuration });
			}
			const headers = groups.filter((g) => g.hasHeaders).map((g) => g.name);
			notifications.info(
				[
					`Copied from VS Code: ${groups.map((g) => g.name).join(', ')}.`,
					without.length && `Without a key: ${without.join(', ')}.`,
					headers.length && `Without their request headers, which can hold keys: ${headers.join(', ')}.`,
					(without.length || headers.length) && 'Add them in Chat: Manage Language Models.'
				]
					.filter(Boolean)
					.join(' ')
			);
			return true;
		} catch (e) {
			notifications.error(`VS Code's models were not copied: ${e instanceof Error ? e.message : String(e)}`);
			return false;
		}
	}

	/** Asks whether to copy, until the reader has answered once. */
	async function offer(): Promise<void> {
		const answered = await data.stat(OFFERED).then(
			() => true,
			(e: { kind?: string }) => {
				if (e.kind === 'missing') return false;
				throw e;
			}
		);
		if (answered) return;
		const groups = await fresh();
		if (!groups.length) return;
		const answer = () => data.write(OFFERED, new Uint8Array()).catch((e: unknown) => console.error('Anvil: the answer about VS Code’s models was not kept', e));
		notifications.prompt(
			info,
			`VS Code has Custom Endpoint models (${groups.map((g) => g.name).join(', ')}). Copy them here? Their keys stay in VS Code: you type each once.`,
			[
				{ label: 'Copy', run: () => void copy().then((worked) => (worked ? answer() : undefined)) },
				{ label: 'No thanks', run: () => void answer() }
			],
			{ sticky: true, onCancel: () => void answer() }
		);
	}

	return { copy, offer };
}

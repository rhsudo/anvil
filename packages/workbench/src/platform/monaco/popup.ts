// The popup on highlighted code offers to ask a model, so it shows only while the reader has one. Type imports only, so
// its test runs without monaco.
import type { ILanguageModelsService } from '@codingame/monaco-vscode-api/vscode/vs/workbench/contrib/chat/common/languageModels.service';
import type { IConfigurationRegistry } from '@codingame/monaco-vscode-api/vscode/vs/platform/configuration/common/configurationRegistry';

type Models = Pick<ILanguageModelsService, 'getLanguageModelIds'> & { onDidChangeLanguageModels(listener: () => void): unknown };
type Defaults = Pick<IConfigurationRegistry, 'registerDefaultConfigurations' | 'deregisterDefaultConfigurations'>;

/** Its setting's default follows the model list; the reader's settings file is never written, and wins. */
export function popupWhileThereIsAModel(models: Models, defaults: Defaults): void {
	const on = [{ overrides: { 'inlineChat.affordance': 'editor' } }];
	let shown = false;
	const follow = () => {
		const any = models.getLanguageModelIds().length > 0;
		if (any === shown) return;
		shown = any;
		if (any) defaults.registerDefaultConfigurations(on);
		else defaults.deregisterDefaultConfigurations(on);
	};
	models.onDidChangeLanguageModels(follow);
	follow();
}

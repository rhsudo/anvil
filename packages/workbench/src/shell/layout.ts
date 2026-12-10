// Ported from Chase's packages/workbench/src/shell/layout.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md).
// Cut to the folder defaults: Anvil's workbench always has a folder, so there is no start screen.
import { LayoutSettings } from '@codingame/monaco-vscode-api/vscode/vs/workbench/services/layout/browser/layoutService';

export const DEFAULT_COLOR_THEME = 'Dark Modern';

export const WORKBENCH_CONFIGURATION_DEFAULTS = {
	[LayoutSettings.ACTIVITY_BAR_LOCATION]: 'top'
} as const;

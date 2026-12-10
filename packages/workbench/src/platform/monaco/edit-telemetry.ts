// Ported from Chase's packages/workbench/src/platform/monaco/edit-telemetry.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md).
import { IAiEditTelemetryService, SyncDescriptor, type IEditorOverrideServices } from '@codingame/monaco-vscode-api';
import { EditSuggestionId } from '@codingame/monaco-vscode-api/vscode/vs/editor/common/textModelEditSource';

/** Replaces monaco-vscode-api's throwing stub; without `createSuggestionId` ghost text never paints. */
class NoopAiEditTelemetryService implements IAiEditTelemetryService {
	readonly _serviceBrand: undefined;

	createSuggestionId(): EditSuggestionId {
		return EditSuggestionId.newId();
	}

	handleCodeAccepted(): void {}

	handleCodeRejected(): void {}
}

export function getEditTelemetryServiceOverride(): IEditorOverrideServices {
	return {
		[IAiEditTelemetryService.toString()]: new SyncDescriptor(NoopAiEditTelemetryService, [], true)
	};
}

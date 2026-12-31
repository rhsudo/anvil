// VS Code draws an answer's list of references ("Used 3 references") only outside agent mode, though Copilot sends it
// there too: the instruction files that went with the question are in it.
type Part = { kind: string; state?: { get(): { serversRequiringInteraction: unknown[] } } };
type Renderer = {
	renderChatContentPart: (content: Part, template: unknown, context: unknown, ...rest: unknown[]) => unknown;
	renderContentReferencesListData(content: Part, label: undefined, context: unknown, template: unknown): unknown;
	updateCompletedResponseDisclosure: (element: unknown, content: Part[], template: unknown, animate: boolean) => void;
	removeCompletedResponseDisclosure(template: unknown): void;
};

/** Before the chat draws its first answer. */
export async function showReferencesInAgentMode(): Promise<void> {
	const { ChatListItemRenderer } = await import('@codingame/monaco-vscode-katex-common/vscode/vs/workbench/contrib/chat/browser/widget/chatListRenderer');
	const proto = ChatListItemRenderer.prototype as unknown as Renderer;
	const { renderChatContentPart, updateCompletedResponseDisclosure } = proto;
	proto.renderChatContentPart = function (this: Renderer, content, template, context, ...rest) {
		if (content.kind === 'references') return this.renderContentReferencesListData(content, undefined, context, template);
		return renderChatContentPart.call(this, content, template, context, ...rest);
	};
	// Two parts before the answer fold into "Completed 2 steps": with this list, that would hide an MCP server's question.
	proto.updateCompletedResponseDisclosure = function (this: Renderer, element, content, template, animate) {
		if (content.some((part) => part.kind === 'mcpServersStarting' && part.state?.get().serversRequiringInteraction.length)) {
			this.removeCompletedResponseDisclosure(template);
		} else updateCompletedResponseDisclosure.call(this, element, content, template, animate);
	};
}

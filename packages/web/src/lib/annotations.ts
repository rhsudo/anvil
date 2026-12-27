// Annotations on a proposed issue, and the feedback they become (goals/new-issue). Ported from Plannotator
// (packages/ui/types.ts `Annotation`, packages/ui/utils/parser.ts `exportAnnotations` / `renderAnnotationEntries`),
// MIT License, Copyright (c) Plannotator contributors. Only comments on a selection and the overall comment are
// ported: no deletions, quick labels, images, pages, threads or line labels (the proposal arrives as HTML, not blocks).

export type Annotation = {
	id: string;
	type: 'COMMENT' | 'GLOBAL_COMMENT';
	/** The selected text (empty for the overall comment). */
	originalText: string;
	text: string;
	/** Where the selection starts in the proposal's text (proposals/quote.ts), for document order and the highlight. */
	offset: number;
	/** How long the selection is in that text (block breaks count as nothing there, unlike in `originalText`). */
	length?: number;
};

/** The feedback the agent gets, in Plannotator's format. The overall comment first, then the rest in document order. */
export function exportAnnotations(annotations: Annotation[], title = 'Issue Feedback', subject = 'issue'): string {
	const anns = annotations.filter((a) => a.text.trim() || a.type === 'COMMENT');
	if (!anns.length) return 'No changes detected.';
	const sorted = [...anns].sort((a, b) => (a.type === b.type ? a.offset - b.offset : a.type === 'GLOBAL_COMMENT' ? -1 : 1));
	let out = `# ${title}\n\n`;
	out += `I've reviewed this ${subject} and have ${sorted.length} piece${sorted.length > 1 ? 's' : ''} of feedback:\n\n`;
	sorted.forEach((a, i) => {
		out += `## ${i + 1}. `;
		const quote = a.text.trim() ? `> ${a.text}\n` : '';
		if (a.type === 'GLOBAL_COMMENT') out += `General feedback about the ${subject}\n${quote}`;
		else out += `Feedback on: "${a.originalText}"\n${quote}`;
		out += '\n';
	});
	return out + '---\n';
}

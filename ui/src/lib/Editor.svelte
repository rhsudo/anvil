<!--
	A Monaco editor for markdown (goals/new-issue): its basics only (no minimap, wrapped lines, the system's light or
	dark theme). Monaco and its one worker load on first use, so pages without an editor stay small.
-->
<script lang="ts" module>
	type Monaco = typeof import('monaco-editor/editor/editor.api');
	let monaco: Promise<Monaco> | undefined;

	function load() {
		monaco ??= (async () => {
			const [api, { default: EditorWorker }] = await Promise.all([
				import('monaco-editor/editor/editor.api'),
				import('monaco-editor/editor/editor.worker?worker'),
				import('monaco-editor/languages/definitions/markdown/register')
			]);
			self.MonacoEnvironment = { getWorker: () => new EditorWorker() };
			return api;
		})().catch((e: unknown) => {
			monaco = undefined;
			throw e;
		});
		return monaco;
	}
</script>

<script lang="ts">
	import { onMount } from 'svelte';

	let {
		value = $bindable(''),
		label,
		placeholder = '',
		height = 224,
		onsave,
		oncancel,
		autofocus = true,
		enterSends = false
	}: {
		value?: string;
		label: string;
		placeholder?: string;
		/** In pixels; a note's editor is shorter than an issue's. */
		height?: number;
		/** ⌘↩ / Ctrl+Enter. */
		onsave?: () => void;
		/** Escape, unless a suggestion list is open. */
		oncancel?: () => void;
		/** Off for an editor that is on the page from the start (not opened by a click): it would pull the page to it. */
		autofocus?: boolean;
		/** A chat's box: Enter is onsave too, Shift+Enter a new line. */
		enterSends?: boolean;
	} = $props();

	let host: HTMLDivElement;
	let error = $state('');
	let editor: import('monaco-editor/editor/editor.api').editor.IStandaloneCodeEditor | undefined;
	// The placeholder can change after the editor exists (New issue's type).
	$effect(() => {
		const text = placeholder;
		editor?.updateOptions({ placeholder: text });
	});

	onMount(() => {
		let gone = false;
		load()
			.then((m) => {
				if (gone) return;
				editor = m.editor.create(host, {
					value,
					language: 'markdown',
					theme: document.documentElement.classList.contains('dark') ? 'vs-dark' : 'vs',
					wordWrap: 'on',
					minimap: { enabled: false },
					lineNumbers: 'off',
					// With no line numbers, the gutter's glyph and folding columns would leave a wide empty margin: 10px, as an input's.
					glyphMargin: false,
					folding: false,
					lineDecorationsWidth: 10,
					lineNumbersMinChars: 0,
					padding: { top: 8, bottom: 8 },
					scrollBeyondLastLine: false,
					automaticLayout: true,
					fontSize: 13,
					placeholder,
					ariaLabel: label
				});
				editor.onDidChangeModelContent(() => (value = editor?.getValue() ?? ''));
				if (onsave) editor.addCommand(m.KeyMod.CtrlCmd | m.KeyCode.Enter, onsave);
				if (onsave && enterSends) editor.addCommand(m.KeyCode.Enter, onsave, '!suggestWidgetVisible');
				if (oncancel) editor.addCommand(m.KeyCode.Escape, oncancel, '!suggestWidgetVisible');
				// The cursor after the text: an edit continues it, and a comment begun by typing keeps its first letter first.
				const end = editor.getModel()?.getFullModelRange().getEndPosition();
				if (end) editor.setPosition(end);
				if (autofocus) editor.focus();
			})
			.catch((e: unknown) => (error = `The editor did not load: ${e instanceof Error ? e.message : String(e)}`));
		return () => {
			gone = true;
			editor?.dispose();
		};
	});
</script>

<div bind:this={host} class="overflow-hidden rounded-md border" style:height="{height}px" data-testid="editor" role="group" aria-label={label}></div>
{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}

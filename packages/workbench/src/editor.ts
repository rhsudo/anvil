// Anvil's own: the plain editors on Anvil's pages (packages/web/src/lib/Editor.svelte), from monaco-vscode-api's editor package,
// the Monaco the workbench runs, so the bundle carries one Monaco. The workbench's services never start on these pages
// (it runs in its own iframe), so this one stays the standalone editor with its own worker and markdown.
import EditorWorker from '@codingame/monaco-vscode-editor-api/esm/vs/editor/editor.worker?worker';
import '@codingame/monaco-vscode-standalone-languages/languages/definitions/markdown/register';
import { initialize } from '@codingame/monaco-vscode-api';

self.MonacoEnvironment = { getWorker: () => new EditorWorker() };
// The base services (the hover's markdown renderer among them): without them `editor.create` throws "Unsupported".
await initialize({});

export * from '@codingame/monaco-vscode-editor-api';

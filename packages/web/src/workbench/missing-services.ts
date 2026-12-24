// monaco-vscode-api stands in for each VS Code service without an override with a class whose members throw. The error
// often reaches only the extension that asked, and the minified build loses the class's name in it. This makes each
// member announce its real name before it throws (`anvil-missing-service`, heard in packages/workbench's
// platform/monaco/missing-services.ts). An upgrade that changes what it relies on fails the build here.
import type { Plugin } from 'vite';

const THROW = 'throw new Error(`Unsupported: ${target.constructor.name}.${propertyKey} is not supported.';
const MEMBER = /^ {4}Unsupported\n\], (\w+)\.prototype, "/gm;

const changed = (file: string) => new Error(`monaco-vscode-api's ${file} changed: Anvil's log of missing services (packages/web/src/workbench/missing-services.ts) no longer fits it`);

/** `tools.js`: the decorator that makes a member throw announces it first. */
export function patchTools(source: string): string {
	if (!source.includes(THROW)) throw changed('tools.js');
	return source.replace(THROW, () => `globalThis.dispatchEvent(new CustomEvent('anvil-missing-service', { detail: \`\${target.constructor.name}.\${propertyKey}\` }));\n        ${THROW}`);
}

/** `missing-services.js`: its classes keep their names through minification. */
export function patchMissingServices(source: string): string {
	const names = [...new Set([...source.matchAll(MEMBER)].map((m) => m[1]))];
	if (!names.length) throw changed('missing-services.js');
	return `${source}\nfor (const [name, service] of Object.entries({ ${names.join(', ')} })) Object.defineProperty(service, 'name', { value: name });\n`;
}

const PATCHES = { 'tools.js': patchTools, 'missing-services.js': patchMissingServices };

export function missingServicesLog(): Plugin {
	const patched = new Set<string>();
	return {
		name: 'anvil-missing-services-log',
		apply: 'build',
		transform: {
			filter: { id: /\/@codingame\/monaco-vscode-api\/(tools|missing-services)\.js$/ },
			handler(source, id) {
				const file = id.slice(id.lastIndexOf('/') + 1) as keyof typeof PATCHES;
				patched.add(file);
				return { code: PATCHES[file](source), map: null };
			}
		},
		generateBundle(options) {
			// SvelteKit builds the server too; the workbench is in the client's.
			if (options.dir?.endsWith('client') && patched.size < Object.keys(PATCHES).length) this.error(changed('files').message);
		}
	};
}

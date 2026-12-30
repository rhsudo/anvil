// Which buttons call Anvil without `press` (packages/design-system/src/press.ts), for source-guards.test.ts: it reads each
// template, and follows a handler's names through the imports to a client of api.ts. By name, not by type: two functions
// of one name can mix up, and then the test names a button that is fine (its PRESS_EXCEPTIONS says why).
import { posix } from 'node:path';
import { parse } from 'svelte/compiler';
import ts from 'typescript';

export interface Source {
	/** From packages/web/src, with `/`. */
	path: string;
	text: string;
}

/** What a tap or a submit starts. */
const PRESSED = ['button', 'form', 'Button', 'IconButton', 'SplitButton', 'PhoneRow'];
/** The same, for a component that has its own buttons (`onAction`): a field's `onchange` isn't one. */
const HANDED = /^on([A-Z]|refresh)/;
/** A call that only reads starts no work. */
const READS = /^(get|list|watch|read|search|check)/;

interface Uses {
	names: Set<string>;
	calls: boolean;
}
interface File {
	text: string;
	imports: string[];
	/** The clients it imports from api.ts. */
	clients: Set<string>;
	defs: Map<string, Uses[]>;
}

/** The functions a piece of code calls or hands on, and whether it calls Anvil itself. */
function usesOf(node: ts.Node, clients: Set<string>): Uses {
	const uses: Uses = { names: new Set(), calls: false };
	const walk = (n: ts.Node) => {
		if (ts.isPropertyAccessExpression(n)) {
			if (ts.isIdentifier(n.expression) && clients.has(n.expression.text)) uses.calls ||= !READS.test(n.name.text);
			else uses.names.add(n.name.text);
		} else if (ts.isIdentifier(n) && !ts.isPropertyAccessExpression(n.parent)) uses.names.add(n.text);
		ts.forEachChild(n, walk);
	};
	walk(node);
	return uses;
}

const parsed = (code: string) => ts.createSourceFile('a.ts', code, ts.ScriptTarget.Latest, true);

function read({ path, text }: Source, has: (path: string) => boolean): File {
	const code = path.endsWith('.svelte') ? [...text.matchAll(/<script[^>]*>([\s\S]*?)<\/script>/g)].map((m) => m[1]).join('\n') : text;
	const file: File = { text, imports: [], clients: new Set(), defs: new Map() };
	const source = parsed(code);
	for (const s of source.statements) {
		if (!ts.isImportDeclaration(s) || !ts.isStringLiteral(s.moduleSpecifier)) continue;
		const spec = s.moduleSpecifier.text;
		const from = spec.startsWith('#lib/') ? `lib/${spec.slice(5)}` : posix.join(posix.dirname(path), spec);
		const names = s.importClause?.namedBindings;
		if (from === 'lib/api.ts') {
			if (names && ts.isNamedImports(names)) for (const e of names.elements) file.clients.add(e.name.text);
		} else if (has(from)) file.imports.push(from);
	}
	const walk = (n: ts.Node) => {
		const body = ts.isFunctionDeclaration(n) || ts.isMethodDeclaration(n) ? n.body : ts.isPropertyDeclaration(n) || ts.isVariableDeclaration(n) || ts.isPropertyAssignment(n) ? n.initializer : undefined;
		const name = body && (n as ts.NamedDeclaration).name;
		// A value isn't an action: only a function, or what makes one.
		if (body && name && 'text' in name && /=>|^\{/.test(body.getText())) file.defs.set(name.text, [...(file.defs.get(name.text) ?? []), usesOf(body, file.clients)]);
		ts.forEachChild(n, walk);
	};
	walk(source);
	return file;
}

export interface Handler {
	path: string;
	/** `onclick`'s or `onsubmit`'s expression, on one line. */
	code: string;
	start: number;
	end: number;
	pressed: boolean;
	/** A phone sheet's row that can't be turned off while another one works. */
	loose: boolean;
}

/** Every handler of a button, a row or a form that calls Anvil. */
export function callers(sources: Source[]): Handler[] {
	const code = sources.filter((s) => /\.(svelte|ts)$/.test(s.path));
	const paths = new Set(code.map((s) => s.path));
	const files = new Map(code.map((s) => [s.path, read(s, (p) => paths.has(p))]));
	const known = new Set<string>();
	/** Where a file's names may come from. A view's methods are often one import further: its type comes from the state it is drawn over. */
	const near = new Map([...files].map(([path, { imports }]) => [path, [...new Set([path, ...imports, ...(path.endsWith('.svelte') ? imports.flatMap((i) => files.get(i)!.imports) : [])])]]));
	const reaches = (path: string, uses: Uses) => uses.calls || [...uses.names].some((n) => near.get(path)!.some((f) => known.has(`${f} ${n}`)));
	for (let grew = true; grew; ) {
		grew = false;
		for (const [path, { defs }] of files)
			for (const [name, all] of defs) {
				if (known.has(`${path} ${name}`) || !all.some((u) => reaches(path, u))) continue;
				known.add(`${path} ${name}`);
				grew = true;
			}
	}
	const found: Handler[] = [];
	for (const [path, { text, clients }] of files) {
		if (!path.endsWith('.svelte')) continue;
		const visit = (n: unknown) => {
			if (Array.isArray(n)) return n.forEach(visit);
			if (!n || typeof n !== 'object') return;
			const node = n as Record<string, unknown> & { name?: string; attributes?: { type: string; name: string; value: true | { expression?: { start: number; end: number } } }[] };
			if (node.name && node.attributes)
				for (const a of node.attributes) {
					if (a.type !== 'Attribute' || a.value === true || !a.value.expression) continue;
					const handed = HANDED.test(a.name);
					if (!handed && !(PRESSED.includes(node.name) && ['onclick', 'onsubmit'].includes(a.name))) continue;
					const { start, end } = a.value.expression;
					const code = text.slice(start, end);
					if (reaches(path, usesOf(parsed(`(${code})`), clients))) found.push({ path, code: (handed ? `${a.name}: ` : '') + code.replace(/\s+/g, ' '), start, end, pressed: presses(code), loose: node.name === 'PhoneRow' && !node.attributes.some((d) => d.name === 'disabled') });
				}
			for (const [key, v] of Object.entries(node)) if (!['loc', 'name_loc', 'parent'].includes(key)) visit(v);
		};
		// `press`, or a function of this file's own that is one.
		const presses = (code: string) => {
			const name = /^(?:[\w.]+ \? undefined : )?(\w+)\(/.exec(code)?.[1];
			return name === 'press' || (!!name && new RegExp(`const ${name} = \\([^\\n]*\\) =>\\s*press\\(`).test(text));
		};
		visit(parse(text, { modern: true }).fragment);
	}
	return found;
}

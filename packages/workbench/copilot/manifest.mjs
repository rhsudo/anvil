// Cuts what needs GitHub's service from Copilot's package.json, and GitHub's two closed packages from it and the lock
// file, as manifest.json says (scripts/build-copilot.sh); `withModel`: the chat's participants that are there only while
// the reader has a model, and `add`: what the chat shows until then. Stops when a name is no longer there.
import { readFileSync, writeFileSync } from 'node:fs';

const read = (path) => JSON.parse(readFileSync(path, 'utf8'));
const { set, cut, withModel, add } = read(new URL('manifest.json', import.meta.url));
const pkg = read('package.json');
const lock = read('package-lock.json');
const fail = (what) => {
	console.error(`packages/workbench/copilot/manifest.json doesn't fit Copilot's package.json: ${what} is not there`);
	process.exit(1);
};

Object.assign(pkg, set);
const gone = { commands: new Set(), languageModelTools: new Set() };
for (const [kind, patterns] of Object.entries(cut)) {
	const id = (x) => x.command ?? x.type ?? x.name ?? x.vendor ?? x.id ?? x.title;
	for (const pattern of patterns) {
		const matches = (x) => new RegExp(`^${pattern}$`).test(id(x));
		const found = pkg.contributes[kind]?.filter(matches) ?? [];
		if (!found.length) fail(`${kind} ${pattern}`);
		for (const x of found) gone[kind]?.add(x.toolReferenceName ?? id(x));
		pkg.contributes[kind] = pkg.contributes[kind].filter((x) => !matches(x));
	}
}
for (const id of withModel) {
	const participant = pkg.contributes.chatParticipants.find((x) => x.id === id) ?? fail(`chatParticipants ${id}`);
	participant.when = [participant.when, 'github.copilot.hasByokModels'].filter(Boolean).join(' && ');
}
for (const [kind, more] of Object.entries(add)) pkg.contributes[kind].push(...more);
// What pointed at them.
const kept = (x) => !gone.commands.has(x.command);
for (const menu of Object.keys(pkg.contributes.menus ?? {})) pkg.contributes.menus[menu] = pkg.contributes.menus[menu].filter(kept);
pkg.contributes.keybindings = pkg.contributes.keybindings?.filter(kept);
for (const group of pkg.contributes.languageModelToolSets ?? []) group.tools = group.tools.filter((name) => !gone.languageModelTools.has(name));

// GitHub's terms forbid shipping these with an app. npm ci refuses if another package needs one.
const closed = /^(node_modules\/)?(@vscode\/copilot-api|@github\/copilot(-.*)?)$/;
const root = lock.packages[''];
root.optionalDependencies = pkg.optionalDependencies;
for (const list of [pkg.dependencies, root.dependencies, lock.packages]) {
	for (const name of Object.keys(list)) if (closed.test(name)) delete list[name];
}
writeFileSync('package.json', JSON.stringify(pkg, null, 2));
writeFileSync('package-lock.json', JSON.stringify(lock, null, 2));

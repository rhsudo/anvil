// The Vite import suffixes the workers use (ui's Vite builds this package from source).
declare module '*?worker' {
	const WorkerConstructor: new () => Worker;
	export default WorkerConstructor;
}

declare module '*?worker&url' {
	const url: string;
	export default url;
}

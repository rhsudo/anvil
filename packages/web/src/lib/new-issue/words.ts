/** An issue saved as written from one box: its first line is the title and the rest its text. One line alone is both. */
export function asWritten(words: string): { title: string; body: string } {
	const [title, ...rest] = words.trim().split('\n');
	return { title: title.trim(), body: rest.join('\n').trim() || title.trim() };
}

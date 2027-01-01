import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mentionAt, mentionCandidates, namesOne, stillShut, tagLabel } from './mentions.ts';

void test('an @ at the end of the text, at the start or after a space, with what follows it', () => {
	assert.deepEqual(mentionAt('@'), { at: 0, query: '' });
	assert.deepEqual(mentionAt('hi @Repo'), { at: 3, query: 'Repo' });
	assert.deepEqual(mentionAt('hi @Repository: an'), { at: 3, query: 'Repository: an' });
	assert.equal(mentionAt('mail me@example.com'), null);
	assert.equal(mentionAt('@Repo\nnext line'), null);
	assert.equal(mentionAt('no tag'), null);
});

void test('the repository and goal sessions of the repository a message reaches, filtered by the query, the repository first', () => {
	const s = (id: string, purpose: string, repo = '/r', running = true, kind = 'claude', state = running ? 'running' : 'closed') => ({ id, purpose, repo, running, kind, state, title: id });
	const sessions = [
		s('Work: Inbox', 'work'),
		s('Repository: r', 'repo'),
		s('Work: Stats', 'work'),
		s('Review: Inbox', 'review'),
		s('New issue', 'issue'),
		s('Ordinary', ''),
		s('Shell', 'repo', '/r', true, 'shell'),
		s('Ended work', 'work', '/r', false),
		s('Work: At rest', 'work', '/r', false, 'claude', 'awaiting'),
		s('Work: Paused', 'work', '/r', false, 'claude', 'paused'),
		s('Repository: other', 'repo', '/other')
	];
	const name = (x: { title: string }) => x.title;
	const ids = (q: string, repo = '/r') => mentionCandidates(sessions, repo, q, name).map((x) => x.id);
	assert.deepEqual(ids(''), ['Repository: r', 'Review: Inbox', 'Work: At rest', 'Work: Inbox', 'Work: Paused', 'Work: Stats']);
	assert.deepEqual(ids('inbox'), ['Review: Inbox', 'Work: Inbox']);
	assert.deepEqual(ids('REPO'), ['Repository: r']);
	assert.deepEqual(ids('', '/other'), ['Repository: other']);
	assert.deepEqual(ids('nothing'), []);
});

void test('a closed list stays shut while typing goes on after its @, and opens for any other @', () => {
	const picked = { at: 0, query: 'Repository: r ' };
	assert.equal(stillShut(mentionAt('@Repository: r and more'), picked), true);
	// The text sent, then a new @ at the same place: the list opens again.
	assert.equal(stillShut(mentionAt('@'), picked), false);
	assert.equal(stillShut(mentionAt('hi @'), picked), false);
	assert.equal(stillShut(null, picked), false);
	assert.equal(stillShut(mentionAt('@Rep'), null), false);
	// Escape while typing "@Re": shut while it goes on, open when the @ is typed anew.
	const escaped = { at: 0, query: 'Re' };
	assert.equal(stillShut(mentionAt('@Rep'), escaped), true);
	assert.equal(stillShut(mentionAt('@'), escaped), false);
});

void test('a tag chip shows a long name cut short, and the CLI only when two sessions share a name', () => {
	assert.equal(tagLabel('Repository: anvil', 'pi', false), 'Repository: anvil');
	assert.equal(tagLabel('Repository: anvil', 'pi', true), 'Repository: anvil · pi');
	assert.equal(tagLabel('Group 1: e2e fails when run from an Anvil session: the server inherits', 'Claude Code', false), 'Group 1: e2e fails when run f…');
});

void test('a typed @name counts as the server reads it: whole, the longest, and one session\'s alone', () => {
	const all = ['Repository: anvil', 'Setup: Login', 'Setup: Login page', 'Setup: Login page', 'Work session'];
	assert.ok(namesOne('@Repository: anvil, look', all));
	assert.ok(namesOne('a@b, then @Setup: Login', all));
	assert.ok(!namesOne('@Repository: anvil2', all), 'a longer word');
	assert.ok(!namesOne('@Setup: Login page', all), 'two sessions share it, and the shorter name is not meant');
	assert.ok(!namesOne('Repository: anvil', all), 'no @');
	assert.ok(!namesOne('@Work session', []));
});

import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { createServer, type IncomingMessage, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { settingsSaved } from './goal.ts';

// PR actions (G11) against a Forgejo that applies what it is sent: convert to draft and back (the WIP title), a label
// and a reviewer from the pickers, then a merge from Summary that turns the state badge to merged.
const TOKEN = 'e2e-actions-token-8c2d';
const HEAD = 'heada1';

let forgejo: Server;
let base = '';
let state: Record<string, unknown> = {};
let writes: { call: string; body: Record<string, unknown> }[] = [];
let ci = 'success';
/** Status reads left before `ci` turns success; -1: never. */
let pendingReads = -1;
/** An auto-merge is scheduled (the timeline says so until the PR merges). */
let scheduled = false;
/** A merge Forgejo refuses: its status and message. */
let refuseMerge: { status: number; message: string } | undefined;
/** The head branch is still on Forgejo (Reopen needs it). */
let branch = true;
/** main asks for passing checks, and lets an administrator (the reader) past. */
let rule = false;
/** Forgejo answers the reviewer and assignee lists this many ms late. */
let candidatesLate = 0;
const MILESTONES = [{ id: 3, title: 'v1.0' }];
const LABELS = [
	{ id: 1, name: 'bug', color: 'ee0701' },
	{ id: 2, name: 'docs', color: '0075ca' }
];

function reset() {
	writes = [];
	ci = 'success';
	refuseMerge = undefined;
	branch = true;
	rule = false;
	candidatesLate = 0;
	state = { title: 'Ship the button', draft: false, state: 'open', merged: false, labels: [], requested_reviewers: [] };
}

const pr = () => {
	const repository = { full_name: 'team/act', name: 'act', owner: { login: 'team' } };
	return {
		number: 1,
		html_url: `${base}/team/act/pulls/1`,
		body: '',
		user: { login: 'ana' },
		mergeable: true,
		created_at: '2026-12-01T09:00:00Z',
		updated_at: `2026-12-01T10:00:${String(writes.length).padStart(2, '0')}Z`,
		assignees: [],
		comments: 0,
		review_comments: 0,
		additions: 1,
		deletions: 0,
		changed_files: 1,
		base: { ref: 'main', sha: 'basea', repo: repository },
		head: { ref: 'act', sha: HEAD, repo: repository },
		...state
	};
};

const diff = ['diff --git a/a.ts b/a.ts', 'index 1111111..2222222 100644', '--- a/a.ts', '+++ b/a.ts', '@@ -1 +1 @@', '-a', '+b', ''].join('\n');

const read = (req: IncomingMessage) =>
	new Promise<Record<string, unknown>>((resolve) => {
		let raw = '';
		req.on('data', (c) => (raw += c));
		req.on('end', () => resolve(raw ? JSON.parse(raw) : {}));
	});

test.beforeAll(async () => {
	reset();
	forgejo = createServer(async (req, res) => {
		const path = req.url?.split('?')[0] ?? '';
		const json = (body: unknown, status = 200) => {
			res.statusCode = status;
			res.setHeader('content-type', 'application/json');
			if (Array.isArray(body)) res.setHeader('x-total-count', String(body.length));
			res.end(JSON.stringify(body));
		};
		if (req.headers.authorization !== `token ${TOKEN}` && path !== '/api/v1/version') return json({ message: 'user does not exist' }, 401);
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') return json([]);
		const pulls = '/api/v1/repos/team/act/pulls/1';
		if (req.method !== 'GET') {
			const body = await read(req);
			writes.push({ call: `${req.method} ${path}`, body });
			if (path === pulls) {
				if (typeof body.title === 'string') state = { ...state, title: body.title, draft: /^(wip:|\[wip\])/i.test(body.title) };
				if (typeof body.state === 'string') state = { ...state, state: body.state };
				if (Array.isArray(body.assignees)) state = { ...state, assignees: (body.assignees as string[]).map((login) => ({ login })) };
				if (typeof body.milestone === 'number') state = { ...state, milestone: MILESTONES.find((m) => m.id === body.milestone) ?? null };
				return json(pr(), 201);
			}
			if (path === `${pulls}/merge` && body.merge_when_checks_succeed) {
				scheduled = true;
				return json({}, 201);
			}
			if (path === `${pulls}/merge` && refuseMerge) return json({ message: refuseMerge.message }, refuseMerge.status);
			if (path === `${pulls}/merge`) {
				state = { ...state, merged: true, state: 'closed' };
				return json({});
			}
			if (path === `${pulls}/requested_reviewers`) {
				state = { ...state, requested_reviewers: (body.reviewers as string[]).map((login) => ({ login })) };
				return json([], 201);
			}
			if (path === '/api/v1/repos/team/act/issues/1/labels') {
				state = { ...state, labels: LABELS.filter((l) => (body.labels as number[]).includes(l.id)) };
				return json(state.labels);
			}
			if (path === '/api/v1/repos/team/act/issues/1/comments') return json({ id: 1, body: body.body }, 201);
			if (path === '/api/v1/repos/team/act/branches/act') {
				branch = false;
				return json({}, 204);
			}
			return json({ message: 'not found' }, 404);
		}
		if (path === pulls) return json(pr());
		// Another PR, closed.
		if (path === '/api/v1/repos/team/act/pulls/2') return json({ ...pr(), number: 2, title: 'Another change', draft: false, state: 'closed' });
		if (path === '/api/v1/repos/team/act/pulls/2.diff') return res.end(diff);
		if (path === '/api/v1/repos/team/act/branches/act') return branch ? json({ name: 'act', commit: { id: HEAD } }) : json({ message: 'not found' }, 404);
		if (rule && path === '/api/v1/repos/team/act/branches/main') return json({ name: 'main', protected: true, enable_status_check: true, effective_branch_protection_name: 'main' });
		if (rule && path === '/api/v1/repos/team/act/branch_protections/main') return json({ rule_name: 'main', enable_status_check: true, apply_to_admins: false });
		if (path === `${pulls}.diff`) return res.end(diff);
		if (path === '/api/v1/repos/team/act')
			return json({ full_name: 'team/act', default_branch: 'main', permissions: { push: true, admin: rule }, allow_merge_commits: true, allow_squash_merge: true, default_merge_style: 'squash' });
		if (path === '/api/v1/repos/team/act/labels') return json(LABELS);
		if (path === '/api/v1/repos/team/act/milestones') return json(MILESTONES);
		// Not paged: Forgejo sends no X-Total-Count here.
		if (/\/(reviewers|assignees)$/.test(path)) {
			res.setHeader('content-type', 'application/json');
			const answer = () => res.end(JSON.stringify([{ login: 'ben' }, { login: 'cy' }]));
			return candidatesLate ? void setTimeout(answer, candidatesLate) : answer();
		}
		if (path.includes(`/${HEAD}/status`) && pendingReads >= 0 && pendingReads-- === 0) ci = 'success';
		const statuses = [{ id: 1, context: 'ci/test', status: ci, created_at: '2026-12-01T10:00:00Z', updated_at: '2026-12-01T10:00:00Z' }];
		if (path === `/api/v1/repos/team/act/commits/${HEAD}/status`) return json({ sha: HEAD, state: ci, statuses });
		if (path === `/api/v1/repos/team/act/statuses/${HEAD}`) return json(statuses);
		if (path === '/api/v1/repos/team/act/actions/runs') return json({ total_count: 0, workflow_runs: [] });
		if (path.endsWith('/issues/1/timeline')) return json(scheduled ? [{ type: 'pull_scheduled_merge', created_at: '2026-12-01T10:00:00Z' }] : []);
		if (/\/(timeline|comments|commits|reviews)$/.test(path)) return json([]);
		json({ message: 'not found' }, 404);
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});

test.afterAll(() => forgejo.close());

async function signIn(page: Page) {
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(base);
	await settingsSaved(page);
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
}

test('draft, a label and a reviewer, then a merge from Summary', async ({ page }) => {
	reset();
	await signIn(page);
	await page.goto('/pr/team/act/1');
	const side = page.getByTestId('pr-sidebar');

	// The pressed one spins until Forgejo has taken it; the others wait, and don't spin.
	const draft = side.getByRole('button', { name: 'Convert to draft' });
	let release!: () => void;
	const held = new Promise<void>((r) => (release = r));
	await page.route('**/anvil.v1.PrService/RunPrAction', async (route) => (await held, await route.continue()), { times: 1 });
	await draft.click();
	await expect(draft).toHaveAttribute('aria-busy', 'true');
	await expect(side.getByRole('button', { name: 'Merge', exact: true })).toBeDisabled();
	await expect(side.locator('[aria-busy=true]')).toHaveCount(1);
	release();
	await expect(page.getByRole('heading', { level: 1 })).toHaveText('WIP: Ship the button');
	await expect(page.getByTestId('pr-state')).toHaveText('draft');
	await expect(side.getByRole('button', { name: 'Merge', exact: true })).toBeDisabled();
	await side.getByRole('button', { name: 'Mark ready for review' }).click();
	await expect(page.getByRole('heading', { level: 1 })).toHaveText('Ship the button');

	await side.getByTestId('labels').getByRole('button', { name: 'Edit' }).click();
	await side.getByTestId('picker-labels').getByLabel('docs').check();
	await expect(side.getByTestId('labels')).toContainText('docs');
	// The label keeps its Forgejo colour.
	await expect(side.getByTestId('labels').locator('i').first()).toHaveCSS('background-color', 'rgb(0, 117, 202)');
	await side.getByTestId('reviewers').getByRole('button', { name: 'Edit' }).click();
	await side.getByTestId('picker-reviewers').getByLabel('ben').check();
	await expect(side.getByTestId('reviewers')).toContainText('ben');

	await side.getByRole('button', { name: 'Merge', exact: true }).click();
	// The merge form is a sheet over the page, opening on the repository's default style.
	const panel = page.getByTestId('merge-panel');
	await expect(panel.getByRole('combobox', { name: 'Merge style' })).toHaveText(/Squash and merge/);
	// Edit commit message starts closed on each opening, whatever was left open before.
	const message = panel.locator('details');
	await panel.getByText('Edit commit message').click();
	await expect(message).toHaveAttribute('open');
	await page.getByRole('dialog', { name: 'Merge #1' }).getByRole('button', { name: 'Cancel' }).click();
	await side.getByRole('button', { name: 'Merge', exact: true }).click();
	await expect(message).not.toHaveAttribute('open');
	await page.getByRole('dialog', { name: 'Merge #1' }).getByRole('button', { name: 'Confirm merge' }).click();
	await expect(page.getByTestId('pr-state')).toHaveText('merged');
	const merge = writes.find((w) => w.call.endsWith('/merge'));
	expect(merge?.body).toMatchObject({ Do: 'squash', head_commit_id: HEAD });
	expect(writes.map((w) => w.call)).toEqual([
		'PATCH /api/v1/repos/team/act/pulls/1',
		'PATCH /api/v1/repos/team/act/pulls/1',
		'POST /api/v1/repos/team/act/issues/1/labels',
		'POST /api/v1/repos/team/act/pulls/1/requested_reviewers',
		'POST /api/v1/repos/team/act/pulls/1/merge'
	]);
});

test('readiness follows checks that finish while the page is open', async ({ page }) => {
	reset();
	ci = 'pending';
	await signIn(page);
	await page.goto('/pr/team/act/1');
	const side = page.getByTestId('pr-sidebar');
	await expect(side.getByRole('button', { name: 'Merge when checks succeed' })).toBeVisible();
	ci = 'success';
	await expect(side.getByRole('button', { name: 'Merge when checks succeed' })).toHaveCount(0, { timeout: 10_000 });
	await expect(side.getByRole('button', { name: 'Merge', exact: true })).toBeEnabled();
});

test('checks that finish before the page starts following them still update readiness', async ({ page }) => {
	reset();
	// The actions' read sees them running; every later read sees them passed (the race CI hit).
	ci = 'pending';
	pendingReads = 1;
	await signIn(page);
	await page.goto('/pr/team/act/1');
	const side = page.getByTestId('pr-sidebar');
	await expect(side.getByRole('button', { name: 'Merge', exact: true })).toBeEnabled({ timeout: 10_000 });
	await expect(side.getByRole('button', { name: 'Merge when checks succeed' })).toHaveCount(0);
});

test('a scheduled merge shows as merged when Forgejo runs it, without a reload', async ({ page }) => {
	reset();
	ci = 'pending';
	await signIn(page);
	await page.goto('/pr/team/act/1');
	const side = page.getByTestId('pr-sidebar');
	await side.getByRole('button', { name: 'Merge when checks succeed' }).click();
	await page.getByRole('dialog', { name: 'Merge #1' }).getByRole('button', { name: 'Merge when checks succeed' }).click();
	await expect(side).toContainText('Merges when its checks succeed.');
	// The checks pass and the side column reads the PR still open; Forgejo merges a moment later.
	ci = 'success';
	await expect(side.getByTestId('readiness')).toHaveText('Ready to merge', { timeout: 10_000 });
	state = { ...state, merged: true, state: 'closed' };
	await expect(page.getByTestId('pr-state')).toHaveText('merged', { timeout: 20_000 });
});

test("a merged PR offers no Merge when its actions' read from before the merge answers after it", async ({ page }) => {
	reset();
	scheduled = false;
	ci = 'pending';
	await signIn(page);
	await page.goto('/pr/team/act/1');
	const merge = page.getByTestId('pr-sidebar').getByRole('button', { name: 'Merge', exact: true });
	await merge.click();

	// The checks pass, so the side column reads the actions again: that answer, from before the merge, is held. So is every
	// later one: it would put the merged state back, and hide what the late answer did.
	const late: (() => Promise<void>)[] = [];
	await page.route('**/anvil.v1.PrService/GetPrActions', async (route) => {
		const response = await route.fetch();
		late.push(() => route.fulfill({ response }));
	});
	ci = 'success';
	await expect.poll(() => late.length, { timeout: 10_000 }).toBeGreaterThan(0);
	const before = late.splice(0);
	await page.getByRole('dialog', { name: 'Merge #1' }).getByRole('button', { name: 'Confirm merge' }).click();
	await expect(page.getByTestId('pr-state')).toHaveText('merged');
	await expect(merge).toHaveCount(0);
	const answered = page.waitForResponse(/PrService\/GetPrActions$/);
	for (const answer of before) await answer();
	await answered;
	// As long as the page would take to show it.
	await page.waitForTimeout(500);
	await expect(merge).toHaveCount(0);
	await page.unrouteAll({ behavior: 'ignoreErrors' });
});

test("an action's late answer changes nothing on the pull request opened meanwhile", async ({ page }) => {
	reset();
	scheduled = false;
	await signIn(page);
	await page.goto('/pr/team/act/1');
	const side = page.getByTestId('pr-sidebar');
	let answer: (() => Promise<void>) | undefined;
	await page.route('**/anvil.v1.PrService/RunPrAction', async (route) => {
		const response = await route.fetch();
		answer = () => route.fulfill({ response });
	});
	await side.getByRole('button', { name: 'Convert to draft' }).click();
	await expect.poll(() => !!answer).toBe(true);

	// A link inside the app: the page stays, and shows the other PR.
	await page.evaluate(() => {
		const a = Object.assign(document.createElement('a'), { href: '/pr/team/act/2' });
		document.body.append(a);
		a.click();
	});
	await expect(page.getByRole('heading', { level: 1 })).toHaveText('Another change');
	await expect(side.getByRole('button', { name: 'Reopen' })).toBeVisible();
	// Later reads stay unanswered: they would put this PR's state back, and hide what the late answer did.
	await page.route('**/anvil.v1.PrService/GetPrActions', () => {});
	const answered = page.waitForResponse(/PrService\/RunPrAction$/);
	await answer?.();
	await answered;
	// As long as the page would take to show it.
	await page.waitForTimeout(500);
	await expect(side.getByRole('button', { name: 'Reopen' })).toBeVisible();
	await expect(side.getByRole('button', { name: 'Mark ready for review' })).toHaveCount(0);
});

// merge-readiness (donor browser check): a merge Forgejo refuses shows its message, and nothing merges.
test('a merge Forgejo refuses says why and leaves the PR open', async ({ page }) => {
	reset();
	scheduled = false;
	refuseMerge = { status: 405, message: 'Not all required status checks have passed' };
	await signIn(page);
	await page.goto('/pr/team/act/1');
	const side = page.getByTestId('pr-sidebar');
	await side.getByRole('button', { name: 'Merge', exact: true }).click();
	const sheet = page.getByRole('dialog', { name: 'Merge #1' });
	await sheet.getByRole('button', { name: 'Confirm merge' }).click();
	await expect(sheet.getByRole('alert')).toContainText('Forgejo would not merge it now');
	await expect(page.getByTestId('pr-state')).toHaveText('open');
	expect(state.merged).toBe(false);
});

// pr-actions (donor browser check): close with a comment, reopen, then delete the branch, each shown without a reload.
test('close with a comment, reopen, and delete the branch, each without a reload', async ({ page }) => {
	reset();
	scheduled = false;
	await signIn(page);
	await page.goto('/pr/team/act/1');
	const side = page.getByTestId('pr-sidebar');
	await side.getByRole('button', { name: 'Close', exact: true }).click();
	await side.getByLabel('Closing comment').fill('Superseded by #2');
	await side.getByRole('button', { name: 'Close PR' }).click();
	await expect(page.getByTestId('pr-state')).toHaveText('closed');
	await side.getByRole('button', { name: 'Reopen' }).click();
	await expect(page.getByTestId('pr-state')).toHaveText('open');
	await side.getByRole('button', { name: 'Close', exact: true }).click();
	await side.getByRole('button', { name: 'Close PR' }).click();
	await expect(page.getByTestId('pr-state')).toHaveText('closed');
	await side.getByRole('button', { name: 'Delete branch' }).click();
	await expect.poll(() => writes.map((w) => w.call)).toContain('DELETE /api/v1/repos/team/act/branches/act');
	await expect(side.getByText('Its branch is deleted. Restore the branch on Forgejo first.')).toBeVisible();
	const comment = writes.find((w) => w.call.endsWith('/issues/1/comments'));
	expect(comment?.body).toMatchObject({ body: 'Superseded by #2' });
});

// pr-actions pickers (donor browser check): an assignee and a milestone apply and show. Anvil applies each tick at once;
// the donor applied the picker on close.
test('an assignee and a milestone from the pickers apply and show', async ({ page }) => {
	reset();
	scheduled = false;
	await signIn(page);
	candidatesLate = 1500;
	await page.goto('/pr/team/act/1');
	const side = page.getByTestId('pr-sidebar');
	// While the candidates load, Edit reads as open and its picker says so.
	await side.getByTestId('assignees').getByRole('button', { name: 'Edit' }).click();
	await expect(side.getByTestId('assignees').getByRole('button', { name: 'Edit' })).toHaveAttribute('aria-expanded', 'true');
	await expect(side.getByTestId('assignees').getByText('Loading…')).toBeVisible();
	await side.getByTestId('picker-assignees').getByLabel('ben').check();
	await expect(side.getByTestId('picker-assignees').getByLabel('ben')).toBeChecked();
	// Closing the picker leaves the section, which shows the assignee.
	await side.getByTestId('assignees').getByRole('button', { name: 'Edit' }).click();
	await expect(side.getByTestId('assignees')).toHaveText(/Assignees\s*Edit\s*ben/);
	await side.getByTestId('milestone').getByRole('button', { name: 'Edit' }).click();
	await side.getByRole('combobox', { name: 'Milestone' }).click();
	await page.getByRole('option', { name: 'v1.0', exact: true }).click();
	await expect.poll(() => writes.length).toBe(2);
	await side.getByTestId('milestone').getByRole('button', { name: 'Edit' }).click();
	await expect(side.getByTestId('milestone')).toHaveText(/Milestone\s*Edit\s*v1\.0/);
	expect(writes).toHaveLength(2);
	expect(writes[0].body).toMatchObject({ assignees: ['ben'] });
	expect(writes[1].body).toMatchObject({ milestone: 3 });
});

test('merge anyway: an admin confirms what is skipped, and a refusal merges nothing', async ({ page }) => {
	reset();
	scheduled = false;
	ci = 'pending';
	await signIn(page);
	// Checks no rule asks for hold nothing: they only warn.
	await page.goto('/pr/team/act/1');
	const side = page.getByTestId('pr-sidebar');
	await expect(side.getByTestId('readiness')).toHaveText('Checks still running');
	await expect(side.getByRole('button', { name: 'Merge', exact: true })).toBeEnabled();
	await expect(side.getByRole('button', { name: 'Merge anyway' })).toHaveCount(0);

	rule = true;
	refuseMerge = { status: 405, message: 'not allowed' };
	await page.reload();
	await expect(side.getByTestId('readiness')).toHaveText('Checks running');
	await side.getByRole('button', { name: 'Merge anyway' }).click();
	const sheet = page.getByRole('dialog', { name: 'Merge #1' });
	await expect(sheet).toContainText(`Required checks haven’t passed on ${HEAD}. If main has CI of its own, it runs after the merge.`);
	await expect(sheet.getByLabel('Why merge without them')).toHaveCount(0);
	expect(writes).toEqual([]);
	await sheet.getByRole('button', { name: 'Merge anyway' }).click();
	await expect(sheet.getByRole('alert')).toContainText('nothing was merged');
	await expect(page.getByTestId('pr-state')).toHaveText('open');

	refuseMerge = undefined;
	await sheet.getByRole('button', { name: 'Merge anyway' }).click();
	await expect(page.getByTestId('pr-state')).toHaveText('merged');
	expect(writes.at(-1)?.body).toMatchObject({ Do: 'squash', force_merge: true, head_commit_id: HEAD });
});

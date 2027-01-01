// Notifications in a browser: Settings › Notifications on both layouts, the real worker, the tap and the icon's count.
// Nothing leaves the machine: the browser's own subscribe is a stand-in, Anvil sends to this file's server in place of
// Apple's or Google's (`ANVIL_PUSH_TO`, debug builds only), and what arrives there is read as RFC 8291 has a browser do and
// handed to the worker by the browser's test interface.
import { devices, type BrowserContext, type Page } from '@playwright/test';
import { createDecipheriv, createECDH, hkdfSync, randomBytes, randomUUID } from 'node:crypto';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { basename, join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { expect, test } from './anvil.ts';
import { repo } from './goal.ts';
import { fits, ok } from './phone.ts';

const PHONE = devices['iPhone 15'].viewport;
/** Longer than Anvil takes to look for something to send (`LOOK_EVERY`, 5 s). */
const A_LOOK = 7000;

interface Told {
	title: string;
	body: string;
	url: string;
	waiting: number;
}

// The push services: they keep every message by its address, and answer as told.
const posts: { to: string; body: Buffer }[] = [];
let answer = 201;
let service: Server | undefined;
async function serviceUrl() {
	service ??= await new Promise<Server>((resolve) => {
		const s = createServer((req, res) => {
			const parts: Buffer[] = [];
			req.on('data', (part: Buffer) => parts.push(part));
			req.on('end', () => {
				posts.push({ to: String(req.headers.to), body: Buffer.concat(parts) });
				res.statusCode = answer;
				res.end();
			});
		}).listen(0, '127.0.0.1', () => resolve(s));
	});
	return `http://127.0.0.1:${(service.address() as AddressInfo).port}/`;
}

test.use({
	// The headless shell, Playwright's usual Chromium, shows no notification and crashes on `setAppBadge`.
	channel: 'chromium',
	serverEnv: async ({}, use) => use({ ANVIL_PUSH_TO: await serviceUrl() })
});
test.afterAll(() => service?.close());
test.beforeEach(() => {
	posts.length = 0;
	answer = 201;
});

/** A browser's side of a subscription, in place of its push service's. */
class Subscriber {
	readonly endpoint = `https://push.example/${randomUUID()}`;
	#keys = createECDH('prime256v1');
	#auth = randomBytes(16);
	#public = this.#keys.generateKeys();
	#read = 0;

	/** Replaces the browser's own subscribe, and notes each count the page gives the icon. */
	async install(context: BrowserContext) {
		await context.addInitScript(
			({ endpoint, keys }) => {
				const bytes = (name: string) => Uint8Array.from(atob(keys[name]), (c) => c.charCodeAt(0)).buffer;
				const made = {
					endpoint,
					getKey: bytes,
					unsubscribe: () => (localStorage.removeItem('subscribed'), Promise.resolve(true))
				};
				PushManager.prototype.subscribe = (o) => {
					if (!o?.userVisibleOnly || new Uint8Array(o.applicationServerKey as ArrayBuffer).length !== 65) throw new Error('Not how Anvil subscribes');
					localStorage.setItem('subscribed', '1');
					return Promise.resolve(made as unknown as PushSubscription);
				};
				PushManager.prototype.getSubscription = () => Promise.resolve(localStorage.getItem('subscribed') ? (made as unknown as PushSubscription) : null);
				const counts: number[] = [];
				Object.assign(window, { counts });
				navigator.setAppBadge = (n) => (counts.push(n ?? -1), Promise.resolve());
			},
			{ endpoint: this.endpoint, keys: { p256dh: this.#public.toString('base64'), auth: this.#auth.toString('base64') } }
		);
	}

	/** What was sent to it since it last asked. */
	got(): Told[] {
		const mine = posts.filter((p) => p.to === this.endpoint).slice(this.#read);
		this.#read += mine.length;
		return mine.map((p) => this.#open(p.body));
	}

	/** The next message, once Anvil sends it. */
	async next(): Promise<Told> {
		let got: Told[] = [];
		await expect.poll(() => (got = got.concat(this.got())).length, { timeout: 15_000 }).toBe(1);
		return got[0];
	}

	/** RFC 8291. */
	#open(body: Buffer): Told {
		const [salt, theirs, sealed] = [body.subarray(0, 16), body.subarray(21, 86), body.subarray(86)];
		const derive = (salt: Buffer, secret: Buffer, info: Buffer | string, n: number) => Buffer.from(hkdfSync('sha256', secret, salt, info, n));
		const secret = derive(this.#auth, this.#keys.computeSecret(theirs), Buffer.concat([Buffer.from('WebPush: info\0'), this.#public, theirs]), 32);
		const opened = createDecipheriv('aes-128-gcm', derive(salt, secret, 'Content-Encoding: aes128gcm\0', 16), derive(salt, secret, 'Content-Encoding: nonce\0', 12));
		opened.setAuthTag(sealed.subarray(-16));
		const text = Buffer.concat([opened.update(sealed.subarray(0, -16)), opened.final()]);
		return JSON.parse(text.subarray(0, -1).toString()) as Told;
	}
}

const state = (page: Page) => page.getByTestId('push-state');
const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const kind = (page: Page, name: string) => page.getByRole('switch', { name, exact: true });

/** A browser that allows notifications, with its own subscriber, on Settings › Notifications. */
async function opened(page: Page, baseURL: string) {
	const phone = new Subscriber();
	await phone.install(page.context());
	await page.context().grantPermissions(['notifications'], { origin: baseURL });
	await page.goto('/?section=notifications');
	await expect(state(page)).toHaveText('Off in this browser');
	return phone;
}

async function turnOn(page: Page) {
	await button(page, 'Turn on').click();
	// With what the page says went wrong, if it does.
	await expect.poll(async () => [await state(page).textContent(), ...(await page.getByRole('alert').allTextContents())]).toEqual(['On in this browser']);
}

/** The browser gets `message` from its push service: the real worker shows it. */
async function arrives(page: Page, origin: string, message: Told) {
	const browser = await page.context().newCDPSession(page);
	const registered = new Promise<string>((resolve) =>
		browser.on('ServiceWorker.workerRegistrationUpdated', ({ registrations }) => {
			const mine = registrations.find((r) => !r.isDeleted);
			if (mine) resolve(mine.registrationId);
		})
	);
	await browser.send('ServiceWorker.enable');
	// Read back while the browser is still putting it up, a notification can be lost: wait until the worker's own call is done.
	await worker(page).evaluate(() => {
		const { registration } = self as unknown as ServiceWorkerGlobalScope;
		Object.assign(self, { put: false });
		registration.showNotification = async (...what) => {
			// Its own again: the prototype's.
			Reflect.deleteProperty(registration, 'showNotification');
			await registration.showNotification(...what);
			Object.assign(self, { put: true });
		};
	});
	await browser.send('ServiceWorker.deliverPushMessage', { origin, registrationId: await registered, data: JSON.stringify(message) });
	await expect.poll(() => worker(page).evaluate(() => (self as unknown as { put: boolean }).put), 'the worker showed it').toBe(true);
	expect(await shown(page)).toContainEqual([message.title, message.body]);
	await browser.detach();
}
const shown = (page: Page) => page.evaluate(async () => (await (await navigator.serviceWorker.ready).getNotifications()).map((n) => [n.title, n.body]));
const worker = (page: Page) => page.context().serviceWorkers()[0];

/** A tap on the notification with these words: the browser's own event, given to the real worker. */
const tap = (page: Page, body: string) =>
	worker(page).evaluate(async (body) => {
		const { registration } = self as unknown as ServiceWorkerGlobalScope;
		const notification = (await registration.getNotifications()).find((n) => n.body === body)!;
		// eslint-disable-next-line @typescript-eslint/no-explicit-any -- the worker's own class, which a page has no type for
		self.dispatchEvent(new (self as any).NotificationEvent('notificationclick', { notification }));
	}, body);

function sql(text: string, ...values: (string | number)[]) {
	const db = new DatabaseSync(join(process.env.ANVIL_E2E_DATA!, 'anvil.db'), { timeout: 5000 });
	try {
		db.prepare(text).run(...values);
	} finally {
		db.close();
	}
}

/** One new thing of each kind, as Anvil stores them. The writes after it publish the lists again. */
class Things {
	#n = 0;
	constructor(
		readonly page: Page,
		readonly dir: string
	) {}

	/** Something waits: Anvil's own notice; its thread. */
	async waits(subject: string) {
		const start = (subject: string) => ok(this.page, 'InboxService/StartThread', { repo: this.dir, subject, body: 'The body, never sent', tags: [] });
		const { threadId } = await start(subject);
		sql("UPDATE inbox_messages SET author = 'anvil', author_name = 'Anvil', sender = 'Anvil' WHERE thread_id = ?", threadId);
		sql("UPDATE inbox_threads SET settles = 'branch', settles_on = ? WHERE id = ?", `o/r:${threadId}`, threadId);
		await start('Hi');
		return threadId as string;
	}

	/** One of each; what each says. */
	async each() {
		const n = ++this.#n;
		// Signed out, Anvil's look at CI keeps a schedule's card, and would drop any other at some moment of these tests.
		const scheduled = { workflow: 'ci.yml', branch: 'main' };
		sql(
			"INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) VALUES (5, 'system', 'forgejo', 'ci', ?, 'ci_card', 'null', ?)",
			`o/r${n}:main`,
			JSON.stringify({ repo: this.dir, target: 'main', url: `https://forge.example/${n}`, sha: `${n}`.repeat(7), result: 'failed', failures: [{ check: 'tests' }], ...scheduled })
		);
		sql("INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) VALUES (?, 'i', ?, ?, ?, 'claude', 'done', 0, 0)", `g${n}`, `g${n}`, `Goal ${n}`, this.dir);
		await ok(this.page, 'IssueService/CreateIssue', { cwd: this.dir, type: 'work', title: `Issue ${n}`, body: 'x' });
		await this.waits(`Question ${n}`);
		return { waits: `Question ${n}`, checks: 'Checks failed on main', goals: 'Its goal is finished' };
	}
}

async function things(page: Page) {
	const { path } = await ok(page, 'LocalService/AddRepo', { path: repo() });
	return new Things(page, path as string);
}

test('notifications are off until turned on for this browser', async ({ page, browser, baseURL }) => {
	test.setTimeout(120_000);
	const phone = await opened(page, baseURL!);
	const some = await things(page);
	const workers = () => page.evaluate(async () => (await navigator.serviceWorker.getRegistrations()).length);
	await some.waits('Before');
	await page.waitForTimeout(A_LOOK);
	expect(posts).toEqual([]);
	expect(await workers(), 'no worker before they are on').toBe(0);

	await turnOn(page);
	expect(await workers()).toBe(1);
	await some.waits('After');
	// What waited already isn't sent.
	expect((await phone.next()).body).toContain('After');
	await page.reload();
	await expect(state(page)).toHaveText('On in this browser');

	// Another browser is off, and turning this one off stops them.
	const other = await browser.newContext({ baseURL });
	const theirs = await opened(await other.newPage(), baseURL!);
	await other.close();
	await button(page, 'Turn off').click();
	await expect(state(page)).toHaveText('Off in this browser');
	await some.waits('Too late');
	await page.waitForTimeout(A_LOOK);
	expect([...phone.got(), ...theirs.got()]).toEqual([]);

	// Where the browser can't: on an iPhone outside the home screen, and once the reader said no. Both layouts.
	const cannot = async (what: () => void, says: RegExp) => {
		const context = await browser.newContext({ baseURL });
		await context.addInitScript(what);
		const there = await context.newPage();
		for (const size of [{ width: 1280, height: 720 }, PHONE]) {
			await there.setViewportSize(size);
			await there.goto('/?section=notifications');
			await expect(there.getByTestId('push-cannot')).toHaveText(says);
			await expect(button(there, 'Turn on')).toHaveCount(0);
		}
		// Anvil works the same without them.
		await there.goto('/inbox');
		await expect(there.getByRole('link', { name: /Too late/ }).first()).toBeVisible();
		await context.close();
	};
	await cannot(() => {
		Reflect.deleteProperty(window, 'PushManager');
		Object.defineProperty(navigator, 'standalone', { value: false });
	}, /^Add Anvil to your home screen first/);
	await cannot(() => Object.defineProperty(Notification, 'permission', { value: 'denied' }), /^This browser refuses/);

	// The browser's question, refused or closed: it never says that they are on.
	for (const [answer, says] of [['denied', /This browser refuses/], ['default', /was not allowed to show notifications/]] as const) {
		const context = await browser.newContext({ baseURL });
		await context.addInitScript((answer) => {
			let permission = 'default';
			Object.defineProperty(Notification, 'permission', { get: () => permission });
			Notification.requestPermission = () => Promise.resolve((permission = answer));
		}, answer);
		const there = await context.newPage();
		for (const size of [{ width: 1280, height: 720 }, PHONE]) {
			await there.setViewportSize(size);
			await there.goto('/?section=notifications');
			await button(there, 'Turn on').click();
			await expect(there.getByText(says)).toBeVisible();
			await expect(there.getByText('Notifications are on in this browser.')).toHaveCount(0);
		}
		await context.close();
	}
});

test('each kind has its own switch', async ({ page, baseURL }) => {
	test.setTimeout(120_000);
	const phone = await opened(page, baseURL!);
	const some = await things(page);
	await turnOn(page);
	const names = { waits: 'Something waits for you', checks: 'Checks failed on main', goals: 'A goal finished' };
	const kinds = Object.keys(names) as (keyof typeof names)[];
	for (const k of kinds) await expect(kind(page, names[k])).toBeChecked();

	const said = page.getByRole('status').filter({ hasText: 'Saved' });
	const only = async (on: string) => {
		for (const k of kinds) {
			if ((await kind(page, names[k]).isChecked()) === (k === on)) continue;
			await kind(page, names[k]).click();
			await expect(said).toBeVisible();
			await expect(kind(page, names[k])).toBeEnabled();
		}
	};
	for (const on of kinds) {
		await only(on);
		await page.reload();
		for (const k of kinds) await expect(kind(page, names[k])).toBeChecked({ checked: k === on });
		const says = await some.each();
		expect((await phone.next()).body).toContain(says[on]);
		// Nor when the next look comes.
		await page.waitForTimeout(A_LOOK);
		expect(phone.got(), `only ${on}`).toEqual([]);
	}

	// One that isn't saved goes back, and says so.
	await page.route('**/anvil.v1.PushService/SetPushSwitches', (r) => r.fulfill({ status: 503, json: { code: 'unavailable', message: 'try again' } }));
	await kind(page, names.waits).click();
	await expect(page.getByRole('alert')).toHaveText('try again');
	await expect(kind(page, names.waits)).not.toBeChecked();
});

test('a tap opens the item, or says it was answered', async ({ page, baseURL }) => {
	test.setTimeout(120_000);
	const phone = await opened(page, baseURL!);
	const some = await things(page);
	await turnOn(page);
	const thread = await some.waits('Which branch');
	const told = await phone.next();
	// It names its repository and its title, never the text.
	expect(told).toMatchObject({ title: basename(some.dir), url: `/inbox?thread=${thread}` });
	expect(told.body).toContain('Which branch');
	expect(JSON.stringify(told)).not.toContain('never sent');

	// Anvil is open: the same page goes there, without loading again.
	await arrives(page, baseURL!, told);
	await page.evaluate(() => Object.assign(window, { same: true }));
	await tap(page, told.body);
	await expect(page).toHaveURL(told.url);
	await expect(page.getByTestId('inbox-message')).toContainText('The body, never sent');
	await expect(page.getByTestId('inbox-settled')).toHaveCount(0);
	expect(await page.evaluate(() => 'same' in window)).toBe(true);
	expect(await shown(page), 'a tap takes it away').toEqual([]);

	// Not open: a new page opens there.
	await arrives(page, baseURL!, told);
	await worker(page).evaluate(() => {
		const { clients } = self as unknown as ServiceWorkerGlobalScope;
		clients.matchAll = () => Promise.resolve([]);
		clients.openWindow = (url) => (Object.assign(self, { opened: url }), Promise.resolve(null));
	});
	await tap(page, told.body);
	await expect.poll(() => worker(page).evaluate(() => (self as unknown as { opened: string }).opened)).toBe(told.url);

	// Answered meanwhile, on another device: it says so, on both layouts.
	await ok(page, 'InboxService/SendMessage', { threadId: thread, body: 'main', tags: [] });
	for (const size of [{ width: 1280, height: 720 }, PHONE]) {
		await page.setViewportSize(size);
		await page.goto(told.url);
		await expect(page.getByTestId('inbox-settled')).toHaveText('Answered: nothing in this thread waits for you.');
	}
});

test("the icon's count follows what waits", async ({ page, baseURL }) => {
	test.setTimeout(120_000);
	const phone = await opened(page, baseURL!);
	const some = await things(page);
	const last = () => page.evaluate(() => (window as unknown as { counts: number[] }).counts.at(-1));
	await expect.poll(last).toEqual(expect.any(Number));
	const before = (await last())!;
	await turnOn(page);
	const first = await some.waits('One');
	// Anvil is open: the page keeps it right.
	await expect.poll(last).toBe(before + 1);
	const told = await phone.next();
	expect(told.waiting).toBe(before + 1);

	// Closed: the message brings it.
	await arrives(page, baseURL!, { ...told, title: 'To start the worker' });
	await worker(page).evaluate(() => {
		(self as unknown as ServiceWorkerGlobalScope).navigator.setAppBadge = (n) => (Object.assign(self, { count: n }), Promise.resolve());
	});
	await arrives(page, baseURL!, told);
	await expect.poll(() => worker(page).evaluate(() => (self as unknown as { count: number }).count)).toBe(before + 1);

	await ok(page, 'InboxService/CloseThread', { threadId: first });
	await expect.poll(last).toBe(before);
});

test('the test button sends one to this browser', async ({ page, baseURL }) => {
	test.setTimeout(120_000);
	await page.setViewportSize(PHONE);
	const phone = await opened(page, baseURL!);
	await fits(page, 'Notifications, off');
	await turnOn(page);
	await fits(page, 'Notifications, on');
	await button(page, 'Send a test').click();
	await expect(page.getByRole('status').filter({ hasText: 'Sent. It shows in a moment.' })).toBeVisible();
	const told = await phone.next();
	expect(told).toMatchObject({ title: 'Anvil', body: 'Notifications reach this browser', url: '/settings?section=notifications' });
	await arrives(page, baseURL!, told);
	expect(posts).toHaveLength(1);

	// One that isn't taken says why; an address its service gave up turns them off.
	answer = 503;
	await button(page, 'Send a test').click();
	await expect(page.getByRole('alert')).toContainText("didn't answer");
	answer = 410;
	await button(page, 'Send a test').click();
	await expect(page.getByRole('alert')).toContainText('Turn them on again');
	await expect(state(page)).toHaveText('Off in this browser');
	await turnOn(page);
});

// Probe for e2e/anvil.ts (scripts/e2e-isolation.test.sh): the file after a timed-out one starts clean.
import { expect, test } from '../anvil.ts';

test('the next file starts clean', async ({ request }) => {
	expect((await (await request.post('/api/anvil.v1.LocalService/GetLocal', { data: {} })).json()).repos ?? []).toEqual([]);
});

// Reads the open pool on testnet; run with `npm run test:testnet`.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { tools } from '../../src/tools.mjs';

const { contracts, holders } = JSON.parse(readFileSync(new URL('../../../artifacts/testnet.json', import.meta.url), 'utf8'));
const pool = contracts.window;

test('a quote adds the new request to the ones already waiting', async () => {
  const before = await tools.status.run({ pool });
  const quote = await tools.quote.run({ pool, shares: '100', cash: before.requested_shares });
  assert.equal(Number(quote.total_requested_with_yours), Number(before.requested_shares) + 100);
  assert.ok(quote.if_this_cash_is_offered.fill_percent < 100);
});

test('an agent gets an unsigned transaction and the name of the signer', async () => {
  const holder = holders.Dana;
  const prepared = await tools.prepare_cancel.run({ pool, holder, shares: '1' });
  assert.equal(prepared.sign_with, holder);
  assert.ok(prepared.transaction_xdr.length > 100);
});

test('a contract that runs other code is refused', async () => {
  await assert.rejects(tools.status.run({ pool: contracts.share }), /does not run this repository's window contract/);
});

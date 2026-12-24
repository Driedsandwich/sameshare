import assert from 'node:assert/strict';
import { test } from 'node:test';
import { UNIT, formatAmount, parseAmount } from '../src/pool.mjs';
import { firstCome, sameRatio } from '../src/split.mjs';

const shares = (...whole) => whole.map((n) => BigInt(n) * UNIT);
const PRICE = 10_200_000n;

test('half the cash pays everyone half, in any order', () => {
  const paid = (requests) => sameRatio(requests, PRICE, 306n * UNIT).map((row) => formatAmount(row.cash));
  assert.deepEqual(paid(shares(300, 100, 200)), ['153.00', '51.00', '102.00']);
  assert.deepEqual(paid(shares(200, 300, 100)), ['102.00', '153.00', '51.00']);
});

test('first come, first served gives the same cash to whoever is first', () => {
  assert.deepEqual(firstCome(shares(300, 100, 200), PRICE, 306n * UNIT).map((row) => formatAmount(row.cash)), ['306.00', '0.00', '0.00']);
});

test('more cash than requests fills everything and keeps the rest', () => {
  assert.deepEqual(sameRatio(shares(1, 2), UNIT, 100n * UNIT).map((row) => row.left), [0n, 0n]);
});

test('rounding never pays out more than the cash offered', () => {
  for (let cash = 1n; cash < 60n; cash += 1n) {
    const paid = sameRatio([7n, 11n, 13n], 14_142_106n, cash).reduce((sum, row) => sum + row.cash, 0n);
    assert.ok(paid <= cash, `paid ${paid} of ${cash}`);
  }
});

test('an empty window pays nothing', () => {
  assert.deepEqual(sameRatio([0n], UNIT, UNIT), [{ sold: 0n, left: 0n, cash: 0n }]);
});

test('amounts survive a round trip and bad ones are refused', () => {
  for (const text of ['0.00', '12.50', '0.0000001', '922337203685.4775807']) assert.equal(formatAmount(parseAmount(text)), text);
  for (const text of ['', '-1', '1.', '1.00000001', '1e3', '1,000']) assert.throws(() => parseAmount(text), /not an amount/);
});

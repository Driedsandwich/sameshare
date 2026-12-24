// The story on testnet from the command line: a day with half the cash, and the window after it.
import { mkdir, writeFile } from 'node:fs/promises';
import { TESTNET, signAndSend, waitUntil } from './chain.mjs';
import { UNIT, formatAmount, openPool, refusal } from './pool.mjs';
import { PRICE, compare, openStory } from './story.mjs';
import { tools } from './tools.mjs';

const CASH = 306_0000000n; // enough for 300 of the 600 requested shares

export async function runDemo({ log = console.log, evidencePath = '.sameshare/evidence.json' } = {}) {
  const evidence = { network: 'testnet', contracts: {}, transactions: {}, refusals: {}, checks: {} };
  const note = (label, hash) => {
    evidence.transactions[label] = hash;
    log(`  ${label.padEnd(34)} ${TESTNET.explorer}/tx/${hash}`);
  };
  const { manager, broker, dana, people, shares, window, contracts } =
    await openStory({ period: 60, grace: 30, firstCutoffIn: 60 }, { log, note });
  evidence.contracts = contracts;
  const asManager = await openPool(window.id, manager);
  const asDana = await openPool(window.id, dana);

  log('4. The cutoff passes');
  await waitUntil(Number((await asManager.current()).cutoff), (s) => log(`  ${s} s to the cutoff`));
  evidence.refusals['request after the cutoff'] = await refusal(() => asDana.request(dana.publicKey(), UNIT));
  evidence.refusals['price 10% away from the last one'] = await refusal(() => asManager.settle(11_000_000n, CASH));
  for (const [what, name] of Object.entries(evidence.refusals)) log(`  refused: ${what} (${name})`);

  log('5. The manager settles with cash for half of the requests');
  const settled = await asManager.settle(PRICE, CASH);
  note('settle window 0', settled.hash);
  log(`  requested ${formatAmount(settled.result.requested)}, filled ${formatAmount(settled.result.filled)}, `
    + `promised by the gate ${formatAmount(settled.result.promised)}, short: ${settled.result.short}`);

  const rows = [];
  for (const [i, { name, shares: requested, race, same }] of compare(CASH).entries()) {
    const paid = await asManager.claim(people[i].holder);
    note(`claim for ${name}`, paid.hash);
    rows.push({ name, requested, race: race.cash, paid: paid.result, expected: same.cash });
  }
  log('');
  log(`  ${'holder'.padEnd(20)}${'requested'.padStart(12)}${'first come'.padStart(12)}${'Sameshare'.padStart(12)}`);
  for (const row of rows) {
    log(`  ${row.name.padEnd(20)}${[row.requested, row.race, row.paid].map((n) => formatAmount(n).padStart(12)).join('')}`);
  }
  log('');

  log('6. Next window: an agent prepares a cancel for client 1002, the broker signs it');
  const rolled = await Promise.all(people.map((person) => asManager.position(person.holder)));
  const prepared = await tools.prepare_cancel.run({
    pool: window.id, holder: people[1].holder, shares: formatAmount(rolled[1].shares),
  });
  note('cancel by client 1002', await signAndSend(prepared.transaction_xdr, broker));
  await waitUntil(Number((await asManager.current()).cutoff), (s) => log(`  ${s} s to the cutoff`));
  const second = await asManager.settle(PRICE, CASH);
  note('settle window 1', second.hash);
  for (const person of [people[0], people[2]]) {
    note(`second claim for ${person.name}`, (await asManager.claim(person.holder)).hash);
  }

  const final = await asManager.current();
  evidence.checks = {
    'every payout equals the published arithmetic': rows.every((row) => row.paid === row.expected),
    'every holder got the same ratio': rows.every((row) => row.paid * rows[0].requested === rows[0].paid * row.requested),
    'nothing is left in the queue': final.requested === 0n,
    'no shares are left in escrow': (await shares.balance({ id: window.id })).result === 0n,
  };
  log('7. Checks');
  for (const [what, ok] of Object.entries(evidence.checks)) log(`  ${ok ? 'PASS' : 'FAIL'}  ${what}`);

  await mkdir('.sameshare', { recursive: true });
  await writeFile(evidencePath, `${JSON.stringify(evidence, null, 2)}\n`);
  log(`\nContract: ${TESTNET.explorer}/contract/${window.id}\nEvidence: ${evidencePath}`);
  return Object.values(evidence.checks).every(Boolean);
}

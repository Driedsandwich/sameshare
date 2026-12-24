// The example everybody can replay on testnet: 600 shares ask for cash that covers half.
import { Asset } from '@stellar/stellar-sdk';
import { TESTNET, connect, deploy, issueShare, ledgerTime, newFundedAccount, send, subAccount } from './chain.mjs';
import { UNIT, openPool } from './pool.mjs';
import { firstCome, sameRatio } from './split.mjs';

const units = (whole) => BigInt(whole) * UNIT;
export const PRICE = 10_200_000n; // 1.02 cash per share
export const HOLDERS = [
  { name: 'Broker client 1001', shares: units(300) },
  { name: 'Broker client 1002', shares: units(100) },
  { name: 'Dana', shares: units(200) },
];

/** What each holder gets under both rules, in the order they asked. */
export function compare(cash) {
  const requests = HOLDERS.map((holder) => holder.shares);
  const race = firstCome(requests, PRICE, cash);
  return sameRatio(requests, PRICE, cash).map((same, i) => ({ ...HOLDERS[i], race: race[i], same }));
}

/** Throwaway accounts, a fund share, its redemption window, and three requests waiting in window 0. */
export async function openStory(terms, { log, note }) {
  log('1. Accounts: a fund manager, a broker with two clients, and Dana');
  const [manager, broker, dana] = await Promise.all([newFundedAccount(), newFundedAccount(), newFundedAccount()]);
  const people = [
    { ...HOLDERS[0], key: broker, holder: subAccount(broker.publicKey(), 1001) },
    { ...HOLDERS[1], key: broker, holder: subAccount(broker.publicKey(), 1002) },
    { ...HOLDERS[2], key: dana, holder: dana.publicKey() },
  ];

  log('2. A fund share only approved accounts can hold, and its redemption window (payouts in testnet XLM)');
  const share = await issueShare(manager, 'FUND', [{ key: broker, amount: 400 }, { key: dana, amount: 200 }]);
  note('issue shares to approved holders', share.issued);
  note('open the share to contracts', share.deployed);
  const cash = Asset.native().contractId(TESTNET.networkPassphrase);
  const window = await deploy(manager, 'window', {
    manager: manager.publicKey(),
    share: share.id,
    cash,
    terms: {
      period: BigInt(terms.period),
      grace: BigInt(terms.grace),
      gate: { tag: 'Shares', values: [units(500)] },
      band_bps: 500,
      start_price: UNIT,
      first_cutoff: BigInt((await ledgerTime()) + terms.firstCutoffIn),
    },
  });
  note('deploy window', window.hash);
  const shares = await connect(share.id, manager);
  note('approve the window as a holder', (await send(shares.set_authorized({ id: window.id, authorize: true }))).hash);

  log('3. Requests, in this order: client 1001, client 1002, Dana');
  for (const person of people) {
    const pool = await openPool(window.id, person.key);
    note(`request by ${person.name}`, (await pool.request(person.holder, person.shares)).hash);
  }
  const contracts = { share: share.id, window: window.id, cash, wasm: { window: window.wasmHash } };
  return { manager, broker, dana, people, shares, window, contracts };
}

// One table of tools, served both as CLI commands and as MCP tools.
// Nothing here signs: `prepare_*` returns an unsigned transaction to review and sign elsewhere.
import { StrKey } from '@stellar/stellar-sdk';
import { z } from 'zod';
import { baseAddress, connect, ledgerTime } from './chain.mjs';
import { UNIT, formatAmount, openPool, parseAmount } from './pool.mjs';
import { sameRatio } from './split.mjs';

const pool = z.string().refine(StrKey.isValidContract, 'a contract id starting with C')
  .describe('Contract id (C…) of the redemption window');
const holder = z.string().refine((a) => StrKey.isValidEd25519PublicKey(a) || StrKey.isValidMed25519PublicKey(a), 'a G… or M… address')
  .describe('Holder: a G… address, or M… for one client of a shared account');
const amount = z.string().regex(/^\d+(\.\d{1,7})?$/, 'a decimal number with up to 7 places');
const shares = amount.describe('Fund shares, e.g. "12.5"');
const cash = amount.describe('Cash the manager brings, e.g. "306"');

export const tools = {
  status: {
    description: 'Current window: phase, time to the cutoff, shares requested, and the cash that keeps the gate promise.',
    input: { pool },
    run: async ({ pool: id }) => {
      const state = await readPool(id);
      const { config, current, now, price, promised } = state;
      return {
        window: current.index,
        phase: phase(state),
        cutoff: iso(current.cutoff),
        seconds_to_cutoff: Math.max(0, Number(current.cutoff) - now),
        requested_shares: formatAmount(current.requested),
        last_price: formatAmount(price),
        gate: describeGate(config.terms.gate),
        promised_shares: formatAmount(promised),
        cash_to_keep_promise: formatAmount(cost(promised, price)),
        manager: config.manager,
      };
    },
  },
  position: {
    description: 'What one holder has waiting and what they can claim now.',
    input: { pool, holder },
    run: async ({ pool: id, holder: who }) => {
      const opened = await openPool(id);
      const [position, current] = [await opened.position(who), await opened.current()];
      return {
        waiting_shares: formatAmount(position.shares),
        claimable_cash: formatAmount(position.accrued),
        up_to_date: position.from_window === current.index,
      };
    },
  },
  window: {
    description: 'The result of a closed window: requested, filled, price, and whether the manager fell short of the gate.',
    input: { pool, index: z.coerce.number().int().min(0).describe('Window number, from 0') },
    run: async ({ pool: id, index }) => {
      const closed = await (await openPool(id)).window(index);
      return {
        window: index,
        cutoff: iso(closed.cutoff),
        requested_shares: formatAmount(closed.requested),
        filled_shares: formatAmount(closed.filled),
        fill_percent: percent(closed.filled, closed.requested),
        price: formatAmount(closed.price),
        promised_shares: formatAmount(closed.promised),
        short_of_promise: closed.short,
        lapsed: closed.lapsed,
      };
    },
  },
  quote: {
    description: 'What a new request would receive in the current window at the last price. Later requests lower the ratio until the cutoff, and the manager may move the price inside the band.',
    input: { pool, shares, cash: cash.optional() },
    run: async ({ pool: id, shares: wanted, cash: offered }) => {
      const state = await readPool(id);
      const mine = parseAmount(wanted);
      const total = state.current.requested + mine;
      const promisedCash = cost(min(total, state.gate), state.price);
      const result = (money) => {
        const [me] = sameRatio([mine, state.current.requested], state.price, money);
        return {
          cash_offered: formatAmount(money),
          fill_percent: percent(me.sold, mine),
          you_receive: formatAmount(me.cash),
          rolls_to_next_window: formatAmount(me.left),
        };
      };
      return {
        phase: phase(state),
        price: formatAmount(state.price),
        total_requested_with_yours: formatAmount(total),
        if_the_gate_is_honoured: result(promisedCash),
        ...(offered && { if_this_cash_is_offered: result(parseAmount(offered)) }),
      };
    },
  },
  prepare_request: {
    description: 'Unsigned transaction that puts shares into the current window (they are escrowed until filled or cancelled).',
    input: { pool, holder, shares },
    run: async ({ pool: id, holder: who, shares: wanted }) => {
      const units = parseAmount(wanted);
      const config = await (await openPool(id)).config();
      const { result: owned } = await (await connect(config.share)).balance({ id: baseAddress(who) });
      if (owned < units) throw new Error(`the holder owns ${formatAmount(owned)} shares, fewer than ${wanted}`);
      return prepare(id, baseAddress(who), 'request', { holder: who, shares: units }, `Escrow ${wanted} shares of ${who} for redemption`);
    },
  },
  prepare_cancel: {
    description: 'Unsigned transaction that takes unfilled shares back. Only while the window is open.',
    input: { pool, holder, shares },
    run: ({ pool: id, holder: who, shares: wanted }) =>
      prepare(id, baseAddress(who), 'cancel', { holder: who, shares: parseAmount(wanted) }, `Return ${wanted} unfilled shares to ${who}`),
  },
  prepare_claim: {
    description: 'Unsigned transaction that pays a holder the cash they earned. Anyone may send it; the money only goes to the holder.',
    input: { pool, holder, payer: holder.optional().describe('Who pays the network fee (default: the holder)') },
    run: ({ pool: id, holder: who, payer }) =>
      prepare(id, baseAddress(payer ?? who), 'claim', { holder: who }, `Pay ${who} everything they can claim`),
  },
  prepare_settle: {
    description: 'For the manager: unsigned transaction that fills every request at one ratio and one price.',
    input: { pool, price: amount.describe('Cash per share, e.g. "1.02"'), cash },
    run: async ({ pool: id, price, cash: offered }) => {
      const { manager } = await (await openPool(id)).config();
      return prepare(id, manager, 'settle', { price: parseAmount(price), cash_offered: parseAmount(offered) }, `Settle at ${price} with up to ${offered} cash`);
    },
  },
};

async function prepare(id, source, method, args, summary) {
  const opened = await openPool(id, { publicKey: source });
  return { summary, sign_with: source, network: 'testnet', transaction_xdr: await opened.prepare(method, args) };
}

async function readPool(id) {
  const opened = await openPool(id);
  const [config, current, now] = await Promise.all([opened.config(), opened.current(), ledgerTime()]);
  const gate = await gateShares(config);
  return { config, current, now, gate, promised: min(current.requested, gate), price: await lastPrice(opened, config, current.index) };
}

/** Shares the manager promises to redeem per window. */
async function gateShares({ share, terms: { gate: { tag, values: [limit] } } }) {
  if (tag === 'Shares') return limit;
  const { result: supply } = await (await connect(share)).total_supply();
  return (supply * BigInt(limit)) / 10_000n;
}

const describeGate = ({ tag, values: [limit] }) =>
  (tag === 'Shares' ? `${formatAmount(limit)} shares per window` : `${limit / 100}% of the supply per window`);

/** The price of the latest window that was settled rather than lapsed. */
async function lastPrice(opened, config, index) {
  for (let i = index - 1; i >= 0; i -= 1) {
    const { price } = await opened.window(i);
    if (price > 0n) return price;
  }
  return config.terms.start_price;
}

function phase({ config, current, now }) {
  if (now < Number(current.cutoff)) return 'open';
  return now < Number(current.cutoff + config.terms.grace) ? 'waiting for the manager to settle' : 'abandoned: anyone can lapse it';
}

const min = (a, b) => (a < b ? a : b);
const cost = (units, price) => (units * price + UNIT - 1n) / UNIT;
const percent = (part, whole) => (whole === 0n ? 0 : Number((part * 10_000n) / whole) / 100);
const iso = (seconds) => new Date(Number(seconds) * 1000).toISOString();

// The redemption window as plain JavaScript: amounts are BigInt units (7 decimals).
import { connect, requireCode, send } from './chain.mjs';

export const UNIT = 10_000_000n;

export const ERRORS = {
  1: 'BadConfig', 2: 'BadAmount', 3: 'PastCutoff', 4: 'BeforeCutoff', 5: 'GraceNotOver',
  6: 'NotEnoughShares', 7: 'TooFarBehind', 8: 'NoSuchWindow', 9: 'PriceOutOfBand',
};

/** Opens only pools that run our window code: another contract could give the same calls another meaning. */
export async function openPool(contractId, account) {
  await requireCode(contractId, 'window');
  const client = await connect(contractId, account);
  const read = async (call) => (await call).result;
  return {
    id: contractId,
    config: () => read(client.config()),
    current: () => read(client.current()),
    window: (index) => read(client.window({ index })),
    position: (holder) => read(client.position({ holder })),
    request: (holder, shares) => send(client.request({ holder, shares })),
    cancel: (holder, shares) => send(client.cancel({ holder, shares })),
    settle: (price, cash) => send(client.settle({ price, cash_offered: cash })),
    lapse: () => send(client.lapse()),
    claim: (holder) => send(client.claim({ holder })),
    /** The unsigned transaction, for a wallet or an agent's own signer. */
    prepare: async (method, args) => (await client[method](args)).toXDR(),
  };
}

/** Run a call that must be refused; returns the contract's error name. */
export async function refusal(call) {
  try {
    await call();
  } catch (error) {
    const name = contractError(error);
    if (name) return name;
    throw error;
  }
  throw new Error('the call was accepted, but it should have been refused');
}

function contractError(error) {
  const code = /Error\(Contract, #(\d+)\)/.exec(String(error?.message ?? error))?.[1];
  return code && (ERRORS[code] ?? `Contract error ${code}`);
}

/** One line a person or an agent can act on. */
export function explain(error) {
  if (error?.issues) return error.issues.map((issue) => `${issue.path.join('.')}: ${issue.message}`).join('; ');
  const name = contractError(error);
  return name ? `the contract refused: ${name}` : String(error?.message ?? error).split('\n')[0];
}

export function parseAmount(text) {
  const match = /^(\d+)(?:\.(\d{1,7}))?$/.exec(String(text).trim());
  if (!match) throw new Error(`not an amount with up to 7 decimals: ${text}`);
  return BigInt(match[1]) * UNIT + BigInt((match[2] ?? '').padEnd(7, '0'));
}

export function formatAmount(units) {
  const sign = units < 0n ? '-' : '';
  const value = units < 0n ? -units : units;
  const fraction = String(value % UNIT).padStart(7, '0').replace(/0+$/, '').padEnd(2, '0');
  return `${sign}${value / UNIT}.${fraction}`;
}

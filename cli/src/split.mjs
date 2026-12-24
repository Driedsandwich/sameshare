// The same arithmetic as the contract, for quotes and for the comparison with
// first come, first served. `requests` is an array of BigInt share units.
import { UNIT } from './pool.mjs';

const ceilDiv = (a, b) => (a + b - 1n) / b;

export function sameRatio(requests, price, cash) {
  const total = requests.reduce((sum, shares) => sum + shares, 0n);
  const affordable = (cash * UNIT) / price;
  const filled = affordable < total ? affordable : total;
  return requests.map((shares) => {
    if (total === 0n) return { sold: 0n, left: shares, cash: 0n };
    const sold = (shares * filled) / total;
    return { sold, left: shares - ceilDiv(shares * filled, total), cash: (sold * price) / UNIT };
  });
}

export function firstCome(requests, price, cash) {
  let left = (cash * UNIT) / price;
  return requests.map((shares) => {
    const sold = shares < left ? shares : left;
    left -= sold;
    return { sold, left: shares - sold, cash: (sold * price) / UNIT };
  });
}

# SPEC — redemption windows where nobody gains by being first

## Who and what
A small tokenised fund receives more redemption requests than it has cash for. First-come-first-served rewards whoever clicks fastest. This contract collects requests until a cutoff, then fills every request at the same ratio and one price, and rolls the unfilled part into the next window.

## Terms
- `share`: burnable SEP-41 fund token, for example a Stellar asset through its built-in contract. If its issuer approves every holder, it must approve the window contract too, because the contract holds the escrow. `cash`: SEP-41 payout token. `UNIT` = 10^7. `price` = cash units per UNIT share units.
- A *position* belongs to a holder = address + optional 64-bit sub-account id (Protocol 30 `W…` or `M…` address). An omnibus account (a broker) can hold one position per client; payouts carry the id in the token's `to_muxed_id`.
- A *window* has an index, a cutoff time, and after settlement: requested R, filled F, price.

## Functions
- `__constructor(manager, share, cash, terms)` with `terms = {period, grace, gate, band_bps, start_price, first_cutoff}`; period >= 60 s, 1 s <= grace <= period / 2, 1 <= band_bps <= 1000000, start_price > 0, first_cutoff > now, share != cash. The terms cannot be changed later. `gate` is what the manager promises to redeem per window: `Shares(n)`, n > 0, or `Supply(bps)`, 1 <= bps <= 10000, a part of `share.total_supply()`. SEP-41 and Stellar assets have no `total_supply`; the constructor calls it, so a pool that could not settle later cannot be deployed.
- `request(holder: MuxedAddress, shares) -> window`: needs holder address auth; only before the cutoff of the current window; shares > 0; escrows shares; adds to an existing position (after bringing it up to date).
- `cancel(holder, shares)`: needs auth; only before the cutoff of the current window; returns unfilled shares to the address.
- `settle(price, cash_offered) -> Window`: needs manager auth; only at or after cutoff, and also after the grace period as long as nobody has closed the window by then; price > 0, cash_offered >= 0. The price is set after the cutoff (forward pricing, so nobody can request against a price already set in the contract) but must lie within `last / (1 + band)` and `last * (1 + band)`, where `last` is the price of the last settled window or `start_price`; otherwise `PriceOutOfBand`. F = min(R, floor(cash_offered * UNIT / price)). Pulls exactly ceil(F * price / UNIT) cash from the manager, burns F escrowed shares, opens the next window. `promised` = min(R, G), where G is n or floor(supply_before * bps / 10000). `short` = promised - F > `DUST` is stored and emitted: paying less than the gate is possible but never silent. `DUST` is a thousandth of a share; see Known limits.
- `lapse()`: anyone, once now >= cutoff + grace and the window is unsettled: records F = 0, `lapsed = true`, `short` by the same rule, opens the next window, so requests can be cancelled again. `request` and `cancel` do the same step by themselves when the grace period is over, so a silent manager cannot trap shares.
- `claim(holder) -> cash`: anyone may call; brings the position up to date through at most 24 windows, transfers all accrued cash to the holder's (muxed) address.
- A position more than 24 windows behind must `claim` (repeatedly if needed) before `request` or `cancel`; both fail with `TooFarBehind` until then. This keeps every call inside the ledger footprint.
- views: `position(holder) -> {shares, accrued, from_window}` (applies up to 24 windows; it is up to date when `from_window` equals the current index), `window(i)`, `current() -> {index, cutoff, requested}`, `config()`.

## Accounting (per position, per settled window it took part in)
- burned_i = ceil(rem_i * F / R); paid_i = floor(floor(rem_i * F / R) * price / UNIT); rem_i -= burned_i.
- Rounding always favours the pool: a holder loses at most one share unit plus one cash unit per window; the contract can never owe more than it holds.
- R for the next window = R - F + new requests. The next cutoff is the first point of the grid `first_cutoff + k * period` that is more than half a period (integer division) after the moment the window was closed.

## Invariants (must be tested)
1. Order: any permutation of the same requests gives every holder the same payout.
2. Splitting one request over k holders never pays more than the unsplit request.
3. Sum paid <= cash pulled; contract cash balance >= sum of accrued, always.
4. Escrowed shares >= sum of open position shares, always.
5. Fill ratio is equal: for two holders in the same window, |paid_a * rem_b - paid_b * rem_a| is within rounding.
6. No request or cancel between cutoff and settle/lapse. Settle before cutoff fails.
7. The manager cannot take cash or shares out.
8. No settlement prices a share outside the band around the previous price.
9. After cutoff + grace a holder gets unfilled shares back with one `cancel`, whatever the manager does in this contract or fails to do. (A holder more than 24 closed windows behind calls `claim` first.)
10. Every window accepts cancels for more than half a period.

## Known limits
- The manager can own shares and request like anyone else, which uses up part of the gate and lowers everyone's ratio. The contract cannot tell which addresses belong to the manager. Every request is a public event with the address on it.
- An issuer that can revoke approval of its share can freeze the escrow by revoking the window contract. Nothing moves until it approves the contract again. The window contract cannot override the rules of the asset it holds.
- A payout to an account that cannot receive the cash token (no trustline, or frozen by the issuer) fails and changes nothing. The cash waits in the position, and `claim` works once the account can receive it.
- Records are kept alive for at least 30 days after they are written. A record left alone for longer may be archived; the next transaction that needs it restores it, for a fee.
- A holder can still ask for more than they want, up to the shares they own, to be cut back less. Escrow makes that a real risk (the whole request may be filled), but does not remove it. Tender offers that prorate have the same property.
- Rounding can cost a holder up to one share unit (10^-7) and one cash unit per window. Example: three holders request 1 unit each and 1 is filled; each gives up 1 unit and is paid 0. The dust stays in the contract, belongs to nobody, and is at most one unit of each per holder and window. Splitting a position therefore never helps. The two units not burned from any position also stay in the queue, which is why a shortfall of up to `DUST` is not called `short`.
- The manager is trusted for the price inside the band and for bringing cash. What the contract adds is that both are public, bounded, and the same for everyone.
- If the true price leaves the band, the manager settles in steps over several windows or lets the window lapse.

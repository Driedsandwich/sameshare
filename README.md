# Sameshare

**For the operations desk of a small tokenised fund, on the day more holders want out than there is cash.** Sameshare is a Stellar contract that collects redemption requests until a cutoff, fills every one of them at the same ratio and one price, and rolls the rest into the next window. Being first gains nothing.

**[Try it in your browser](https://driedsandwich.github.io/sameshare/)**: move the cash, see who gets what, then press *Run it on testnet* to settle that exact case on Stellar. No wallet and no real money.

![Two charts of the same cash. First come, first served pays the first holder in full and the other two nothing. Sameshare pays all three half of what they asked for.](web/card.png)

In the demo, 600 shares ask for cash that covers 300:

| Holder (in the order they asked) | Asked for | First come, first served | Sameshare |
|---|---:|---:|---:|
| Broker client 1001 | 300 shares | 306.00 | 153.00 |
| Broker client 1002 | 100 shares | 0.00 | 51.00 |
| Dana | 200 shares | 0.00 | 102.00 |

## How to run

You need Node 22.12 or newer. No wallet, no Rust, no keys: the demo makes throwaway testnet accounts.

```sh
npm ci
npm run demo
```

It takes about two and a half minutes, most of it waiting for two real cutoffs. It issues a fund share that only approved accounts can hold, deploys the redemption window, runs the story in the table on Stellar testnet, prints a link for every transaction, and ends with four checks. It exits with an error if any check fails. The transaction hashes are saved in `.sameshare/evidence.json`.

### The page

```sh
npm run web    # http://localhost:4173
```

The page uses the same code as the command line. *Run it on testnet* makes throwaway accounts inside the page, deploys the contract, settles with the cash you chose and compares the payouts with the chart. It takes about two minutes.

### Ask the open pool

A pool with the same three requests stays open on testnet until 22 February 2027, unless Stellar resets testnet first (a reset clears every contract; `npm run demo` then builds a new one). Reading it takes seconds:

```sh
npx sameshare status --pool CAPVXQSI54MLROL2H6OMDQABVNH7Z7QUBQZTUWTFA4LE4LDXKV77ERZK
npx sameshare quote --pool CAPVXQSI54MLROL2H6OMDQABVNH7Z7QUBQZTUWTFA4LE4LDXKV77ERZK --shares 100 --cash 306
```

`quote` answers the question a holder has: *if I ask for 100 shares now, what do I get?* It shows the result if the manager keeps the fund's promise, and if they bring the amount you name.

### Tests

```sh
npm test                  # arithmetic, command line and agent interface; no network
npm run test:testnet      # reads the open pool and prepares a transaction; about ten seconds
npm run test:contracts    # the contract; needs Rust, the version is pinned in rust-toolchain.toml
npm run build:contracts   # rebuilds artifacts/window.wasm; needs Stellar CLI 30
```

## On testnet

| | Contract |
|---|---|
| Redemption window | [`CAPVXQSI54MLROL2H6OMDQABVNH7Z7QUBQZTUWTFA4LE4LDXKV77ERZK`](https://stellar.expert/explorer/testnet/contract/CAPVXQSI54MLROL2H6OMDQABVNH7Z7QUBQZTUWTFA4LE4LDXKV77ERZK) |
| Example fund share (a Stellar asset) | [`CCNEWNQY343H32VEBX4W6TLJ3OE2WPN5OJGTEMQA6CZJCSADMIX7RXJH`](https://stellar.expert/explorer/testnet/contract/CCNEWNQY343H32VEBX4W6TLJ3OE2WPN5OJGTEMQA6CZJCSADMIX7RXJH) |

The holders and every transaction that opened this pool are in [`artifacts/testnet.json`](artifacts/testnet.json). The deployed code is the wasm in `artifacts/`; its hash is in `artifacts/SHA256SUMS`.

## How it works

1. **Request.** A holder puts shares into the current window. The contract escrows them. Until the cutoff they can be taken back.
2. **Settle.** After the cutoff the manager names a price and brings cash. The contract works out one ratio for the whole window. The price can only move inside a band around the last one, and it is set after requests close, so nobody can trade against a price they already know.
3. **Claim.** Each holder's part is worked out from that ratio when they claim. The work of settling does not grow with the number of requests.
4. **Roll.** What was not filled waits in the next window and can be cancelled there.

Three things the contract does for holders:

- **A broken promise is on the record.** The fund's gate says how much it redeems per window, as a number of shares or a part of the supply. Paying less is possible, but the window is then marked `short` in storage and in the event.
- **A silent manager cannot trap shares.** If a window is not settled within the grace period, holders can take their shares back with `cancel`.
- **Clients of a shared account stay separate.** A broker can hold every client under one address. Each client has their own position and gets their own payout, tagged with their id, through Stellar's muxed addresses.

The accounting rules and the ten properties the tests check are in [docs/SPEC.md](docs/SPEC.md).

## Which fund shares it works with

Any burnable [SEP-41](https://github.com/stellar/stellar-protocol/blob/master/ecosystem/sep-0041.md) token, including a Stellar asset. The demo's share is a Stellar asset that only accounts approved by the issuer can hold. The issuer approves the window contract the same way, because the contract holds the requested shares until they are filled or cancelled.

## Why these rules

Interval funds in the United States already work this way on paper ([17 CFR 270.23c-3](https://www.law.cornell.edu/cfr/text/17/270.23c-3)): when holders tender more than the fund offered to buy back, it repurchases "on a pro rata basis", the price is set no earlier than the request deadline, and requests can be withdrawn until that deadline. Sameshare puts those three ideas in a contract, so a holder can check them instead of trusting a back office. It is not a compliance product.

## For AI agents

Every command prints JSON and is also a tool over the Model Context Protocol:

```json
{ "mcpServers": { "sameshare": { "command": "node", "args": ["cli/sameshare.mjs", "mcp"] } } }
```

An agent can read a pool, quote a request, and prepare a transaction. Every command first checks that the contract runs the code in `artifacts/window.wasm`, so a look-alike contract cannot pass off another transaction under a familiar name. None of these tools signs: `prepare_request`, `prepare_cancel`, `prepare_claim` and `prepare_settle` return an unsigned transaction and say whose signature it needs. In step 6 of the demo an agent tool prepares a cancel and the broker's key signs it.

## What it does not do

- It does not find the cash or the right price. The manager is trusted for both; the contract makes them public, bounded and the same for everyone.
- A holder can still ask for more than they want, hoping to be cut back less. Escrow makes that a real risk, because the whole request may be filled. It does not make it impossible.
- It follows the rules of the share it holds. If the issuer of a revocable asset withdraws the window contract's approval, the shares inside stay frozen until the approval is back.
- It has not been audited, and it runs on testnet only.

## Layout

```
contracts/window   the redemption window (Rust, Soroban)
cli/               the demo, the commands and the agent server
web/               the page; `npm run build:web` writes it to dist/
artifacts/         the built contract and the testnet record
docs/SPEC.md       rules, properties and known limits
```

MIT licence. The contract is built with [soroban-sdk](https://github.com/stellar/rs-soroban-sdk) (Apache-2.0, text in `artifacts/LICENSE-APACHE-2.0`). The page uses the [Archivo](https://github.com/Omnibus-Type/Archivo) typeface (OFL-1.1, `npm run build:web` writes its licence, and those of the bundled packages, to `dist/LICENSES.txt`).

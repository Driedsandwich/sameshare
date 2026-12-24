# Working in this repository

- Demo: `npm ci && npm run demo` (testnet, about two and a half minutes, no keys needed).
- Fast checks: `npm test`, `npm run test:testnet`, then `npm run test:contracts` (run it from this folder, so the pinned Rust version applies).
- Page: `npm run web` serves it on localhost:4173, `npm run build:web` writes `dist/`. It imports `cli/src/` directly; anything there that both use must run in Node and in a browser. The one difference, reading the wasm file, is behind `#artifacts` in `package.json`.
- `docs/SPEC.md` is the source of truth. Change it first, then the tests, then the contract.
- After a contract change run `npm run build:contracts` and commit `artifacts/`. The demo deploys those files, not your local build folder.
- Amounts are integers with 7 decimals: `BigInt` in JavaScript, `i128` in Rust. Do not use floating point for money.
- `cli/src/tools.mjs` is the only list of commands. The command line and the MCP server both read it.
- Commands never sign. Keep it that way: a new `prepare_*` tool returns an unsigned transaction.

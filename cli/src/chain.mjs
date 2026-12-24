// Everything that touches the network: accounts, deployment, contract calls.
import {
  Account, Asset, AuthRequiredFlag, AuthRevocableFlag, Keypair, MuxedAccount, Networks, Operation, StrKey,
  TransactionBuilder, contract, rpc,
} from '@stellar/stellar-sdk';
import { readWasm } from '#artifacts';

export const TESTNET = {
  rpcUrl: globalThis.process?.env.SAMESHARE_RPC_URL ?? 'https://soroban-testnet.stellar.org',
  networkPassphrase: Networks.TESTNET,
  explorer: 'https://stellar.expert/explorer/testnet',
};

export const server = new rpc.Server(TESTNET.rpcUrl);

export async function newFundedAccount() {
  const keypair = Keypair.random();
  await server.fundAddress(keypair.publicKey());
  return keypair;
}

/** Client options that let `keypair` pay for and sign its own calls. */
export function signer(keypair) {
  return {
    ...TESTNET,
    publicKey: keypair.publicKey(),
    ...contract.basicNodeSigner(keypair, TESTNET.networkPassphrase),
  };
}

export async function loadWasm(name) {
  const bytes = await readWasm(name);
  return { bytes, hash: await sha256(bytes) };
}

async function sha256(bytes) {
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
  return Array.from(digest, (byte) => byte.toString(16).padStart(2, '0')).join('');
}

/** Upload (only if the network does not have it yet) and deploy one contract. */
export async function deploy(keypair, name, args) {
  const { bytes, hash } = await loadWasm(name);
  const upload = await contract.Client.deploy(args, {
    ...signer(keypair),
    wasmHash: await uploadWasm(keypair, bytes, hash),
  });
  const sent = await upload.signAndSend();
  return { client: sent.result, id: sent.result.options.contractId, hash: txHash(sent), wasmHash: hash };
}

async function uploadWasm(keypair, bytes, hash) {
  try {
    await server.getContractWasmByHash(hash, 'hex');
    return hash;
  } catch {
    // Not on this network yet: upload it below.
  }
  await invoke(keypair, Operation.uploadContractWasm({ wasm: bytes }));
  return hash;
}

/**
 * A fund share issued as a Stellar asset that only approved accounts can hold,
 * and the contract through which other contracts can move it. `holders` are
 * `{ key, amount }`, with the amount in whole shares.
 */
export async function issueShare(issuer, code, holders) {
  const asset = new Asset(code, issuer.publicKey());
  const issue = await build(issuer, [
    Operation.setOptions({ setFlags: AuthRequiredFlag | AuthRevocableFlag }),
    ...holders.flatMap(({ key, amount }) => [
      Operation.changeTrust({ asset, source: key.publicKey() }),
      Operation.setTrustLineFlags({ asset, trustor: key.publicKey(), flags: { authorized: true } }),
      Operation.payment({ asset, destination: key.publicKey(), amount: String(amount) }),
    ]),
  ]);
  issue.sign(issuer, ...holders.map(({ key }) => key));
  const issued = await submit(issue);
  const deployed = await invoke(issuer, Operation.createStellarAssetContract({ asset }));
  return { id: asset.contractId(TESTNET.networkPassphrase), issued, deployed };
}

async function build(source, operations) {
  const builder = new TransactionBuilder(await server.getAccount(source.publicKey()), {
    fee: '1000000', networkPassphrase: TESTNET.networkPassphrase,
  });
  operations.forEach((operation) => builder.addOperation(operation));
  return builder.setTimeout(120).build();
}

/** Simulate, sign and send one contract operation; returns the transaction hash. */
async function invoke(keypair, operation) {
  const ready = await server.prepareTransaction(await build(keypair, [operation]));
  ready.sign(keypair);
  return submit(ready);
}

/**
 * A client for `contractId`. `account` is a Keypair (signs its own calls),
 * `{ publicKey }` (builds calls for someone else to sign), or absent (read-only).
 */
export function connect(contractId, account) {
  const options = account instanceof Keypair ? signer(account) : { ...TESTNET, ...account };
  return contract.Client.from({ ...options, contractId });
}

/** Throws unless `contractId` runs exactly the code in artifacts/<name>.wasm. */
export async function requireCode(contractId, name) {
  const [{ hash }, deployed] = await Promise.all([loadWasm(name), readCode(contractId)]);
  if (await sha256(deployed) !== hash) {
    throw new Error(`${contractId} does not run this repository's ${name} contract`);
  }
}

async function readCode(contractId) {
  try {
    return await server.getContractWasmByContractId(contractId);
  } catch (error) {
    // The contract of an asset is built into the network and has no code to read.
    if (/Stellar Asset Contract/.test(error.message)) return new Uint8Array();
    throw error;
  }
}

/** Sign and send an assembled call; returns its result and transaction hash. */
export async function send(call) {
  const tx = await call;
  const sent = await tx.signAndSend();
  return { result: sent.result, hash: txHash(sent) };
}

/** Sign a prepared transaction and wait for it, as a wallet would. */
export async function signAndSend(xdr, keypair) {
  const transaction = TransactionBuilder.fromXDR(xdr, TESTNET.networkPassphrase);
  transaction.sign(keypair);
  return submit(transaction);
}

async function submit(transaction) {
  const { hash } = await server.sendTransaction(transaction);
  const done = await server.pollTransaction(hash, { attempts: 30 });
  if (done.status !== 'SUCCESS') throw new Error(`transaction ${done.status}: ${hash}`);
  return hash;
}

export function txHash(sent) {
  return sent.sendTransactionResponse.hash;
}

/** One client's sub-account under a shared account: the M… form of G… plus an id. */
export function subAccount(address, id) {
  return new MuxedAccount(new Account(address, '0'), String(id)).accountId();
}

/** The G… address behind a G… or M… address. */
export function baseAddress(address) {
  return StrKey.isValidMed25519PublicKey(address) ? MuxedAccount.fromAddress(address, '0').baseAccount().accountId() : address;
}

export async function ledgerTime() {
  const { sequence } = await server.getLatestLedger();
  const { ledgers } = await server.getLedgers({ startLedger: sequence, pagination: { limit: 1 } });
  return Number(ledgers[0].ledgerCloseTime);
}

export async function waitUntil(time, onWait = () => {}) {
  for (;;) {
    const now = await ledgerTime();
    if (now >= time) return now;
    onWait(time - now);
    await new Promise((resolve) => setTimeout(resolve, Math.min((time - now) * 1000, 5000)));
  }
}

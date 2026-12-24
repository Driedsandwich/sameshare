// Maintainers: open the long-lived example pool on testnet and record it in artifacts/testnet.json.
import { writeFile } from 'node:fs/promises';
import { openStory } from './src/story.mjs';

const DAY = 86_400;
const transactions = {};
const { contracts, people } = await openStory(
  { period: 90 * DAY, grace: 5 * DAY, firstCutoffIn: 60 * DAY },
  { log: console.log, note: (label, hash) => { transactions[label] = hash; } },
);
const holders = Object.fromEntries(people.map(({ name, holder }) => [name, holder]));
await writeFile(new URL('../artifacts/testnet.json', import.meta.url),
  `${JSON.stringify({ network: 'testnet', opened: new Date().toISOString(), contracts, holders, transactions }, null, 2)}\n`);
console.log(`example pool: ${contracts.window}`);

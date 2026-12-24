// Build the contract and refresh artifacts/ (only needed after a contract change).
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const out = fileURLToPath(new URL('../artifacts', import.meta.url));
const built = mkdtempSync(join(tmpdir(), 'sameshare-'));
execFileSync('stellar', ['contract', 'build', '--locked', '--optimize', '--out-dir', built], { cwd: root, stdio: 'inherit' });
const bytes = readFileSync(join(built, 'sameshare_window.wasm'));
const sum = `${createHash('sha256').update(bytes).digest('hex')}  window.wasm\n`;
writeFileSync(`${out}/window.wasm`, bytes);
writeFileSync(`${out}/SHA256SUMS`, sum);
console.log(sum);

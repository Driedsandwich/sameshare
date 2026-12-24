// Builds the page into dist/. With --serve: also serves it on localhost and rebuilds on change.
import { copyFile, mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import * as esbuild from 'esbuild';

const root = fileURLToPath(new URL('../', import.meta.url));
const at = (path) => root + path;

/** The licence of every package that ends up in the bundle, in dist/LICENSES.txt. */
async function writeLicences({ outputs }) {
  const bundled = Object.values(outputs)
    .flatMap(({ inputs }) => Object.entries(inputs))
    .filter(([, { bytesInOutput }]) => bytesInOutput > 0)
    .map(([file]) => /^node_modules\/(@[^/]+\/)?[^/]+/.exec(file)?.[0]);
  const folders = [...new Set(bundled.filter(Boolean))].sort();
  const texts = await Promise.all(folders.map(async (folder) => {
    const { name, version, license } = JSON.parse(await readFile(at(`${folder}/package.json`), 'utf8'));
    const file = (await readdir(at(folder))).find((entry) => /^licen[cs]e/i.test(entry));
    return `${name} ${version} (${license})\n\n${await readFile(at(`${folder}/${file}`), 'utf8')}`;
  }));
  await writeFile(at('dist/LICENSES.txt'), texts.join(`\n${'-'.repeat(72)}\n\n`));
}

await mkdir(at('dist/artifacts'), { recursive: true });
await Promise.all([
  ['web/index.html', 'dist/index.html'],
  ['web/icon.svg', 'dist/icon.svg'],
  ['web/card.png', 'dist/card.png'],
  ['artifacts/window.wasm', 'dist/artifacts/window.wasm'],
].map(([from, to]) => copyFile(at(from), at(to))));

const options = {
  absWorkingDir: root,
  entryPoints: ['web/main.mjs', 'web/style.css'],
  outdir: 'dist',
  bundle: true,
  format: 'esm',
  target: 'es2022',
  minify: true,
  legalComments: 'none',
  metafile: true,
  loader: { '.woff2': 'file' },
};

const { metafile } = await esbuild.build(options);
await writeLicences(metafile);
console.log('built dist/');

if (process.argv.includes('--serve')) {
  const context = await esbuild.context(options);
  await context.watch();
  const { port } = await context.serve({ servedir: at('dist'), host: '127.0.0.1', port: 4173 });
  console.log(`http://localhost:${port}`);
}

// Where Node finds the built contracts. The page has its own version in web/artifacts.mjs.
import { readFile } from 'node:fs/promises';

export const readWasm = (name) => readFile(new URL(`../../artifacts/${name}.wasm`, import.meta.url));

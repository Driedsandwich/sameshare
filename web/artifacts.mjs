// Where the page finds the built contracts; web/build.mjs copies them next to it.
export async function readWasm(name) {
  const response = await fetch(`artifacts/${name}.wasm`);
  if (!response.ok) throw new Error(`could not load ${name}.wasm (${response.status})`);
  return new Uint8Array(await response.arrayBuffer());
}

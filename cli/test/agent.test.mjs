import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StdioClientTransport } from '@modelcontextprotocol/sdk/client/stdio.js';
import { tools } from '../src/tools.mjs';

const cli = fileURLToPath(new URL('../sameshare.mjs', import.meta.url));

test('an MCP client sees every tool and gets readable refusals', async (t) => {
  const client = new Client({ name: 'test', version: '1' });
  await client.connect(new StdioClientTransport({ command: process.execPath, args: [cli, 'mcp'] }));
  t.after(() => client.close());
  const listed = await client.listTools();
  assert.deepEqual(listed.tools.map((tool) => tool.name).sort(), Object.keys(tools).sort());
  const refused = await client.callTool({ name: 'status', arguments: { pool: 'not-a-contract' } });
  assert.equal(refused.isError, true);
  assert.match(refused.content[0].text, /contract id starting with C/);
});

test('the command line explains a bad argument as JSON and exits 1', () => {
  const run = spawnSync(process.execPath, [cli, 'position', '--pool', 'x', '--holder', 'y'], { encoding: 'utf8' });
  assert.equal(run.status, 1);
  assert.match(JSON.parse(run.stderr).error, /pool: .*holder: /);
});

test('an unknown command prints the usage and exits 2', () => {
  const run = spawnSync(process.execPath, [cli, 'nope'], { encoding: 'utf8' });
  assert.equal(run.status, 2);
  assert.match(run.stderr, /sameshare quote --pool … --shares … \[--cash …\]/);
});

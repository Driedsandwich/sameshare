// The same tools for AI agents, over the Model Context Protocol (stdio).
import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js';
import { explain } from './pool.mjs';
import { tools } from './tools.mjs';

export async function serve(version) {
  const server = new McpServer({ name: 'sameshare', version });
  for (const [name, tool] of Object.entries(tools)) {
    server.registerTool(name, {
      description: tool.description,
      inputSchema: tool.input,
      annotations: { readOnlyHint: true, openWorldHint: true },
    }, async (args) => {
      try {
        return { content: [{ type: 'text', text: JSON.stringify(await tool.run(args), null, 2) }] };
      } catch (error) {
        return { isError: true, content: [{ type: 'text', text: explain(error) }] };
      }
    });
  }
  await server.connect(new StdioServerTransport());
}

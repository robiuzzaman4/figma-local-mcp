# Figma Local MCP

A local [Model Context Protocol (MCP)](https://modelcontextprotocol.io/) server and Figma Desktop plugin bridge. It lets AI coding assistants (such as Antigravity, Claude Desktop, Cursor, or any stdio MCP client) read your live Figma selection, inspect nodes, export SVG/PNG assets, and read local variables and styles—without needing Figma's cloud REST API or personal access tokens.

## How It Works

1. Your MCP client launches `dist/server.js` over **stdio**.
2. The server starts a local HTTP bridge on `http://localhost:3055`.
3. The **Figma Local MCP** plugin running inside **Figma Desktop** long-polls `http://localhost:3055` and executes read/export commands against your open Figma document.

---

## Prerequisites

- **Node.js** (v20+ recommended)
- **pnpm** (or **npm**)
- **Figma Desktop** app (required for importing local development plugins)

---

## Step-by-Step Setup

### 1. Clone and install dependencies

```bash
git clone <your-repo-url>
cd figma-local-mcp
pnpm install
```

*(If you use npm instead of pnpm, run `npm install`.)*

### 2. Build the server and plugin

```bash
pnpm run build
```

This compiles:
- `src/server.ts` → `dist/server.js` (the MCP server)
- `plugin/code.ts` → `plugin/code.js` (the Figma plugin)

### 3. Connect your MCP client

Add the server to your MCP client configuration (e.g., Antigravity, Claude Desktop, or Cursor) using the **absolute path** to `dist/server.js`:

```json
{
  "mcpServers": {
    "figma-local": {
      "command": "node",
      "args": ["/absolute/path/to/figma-local-mcp/dist/server.js"]
    }
  }
}
```

On Windows, use either forward slashes or escaped backslashes:

```json
{
  "mcpServers": {
    "figma-local": {
      "command": "node",
      "args": ["C:/path/to/figma-local-mcp/dist/server.js"]
    }
  }
}
```

Restart or reload your MCP client so it starts the `figma-local` server.

### 4. Import the plugin into Figma Desktop

1. Open **Figma Desktop** and open any design file.
2. In the menu, go to **Plugins > Development > Import plugin from manifest...**
3. Select `plugin/manifest.json` from this repository.

### 5. Run the plugin and verify the connection

1. In Figma Desktop, run **Plugins > Development > Figma Local MCP**.
2. A small status window will open showing **Connected** (on `:3055`). **Keep this window open** while your AI assistant is reading from Figma.
3. In your MCP client, test the connection by asking the assistant to run `ping_figma` or read your current Figma selection.

---

## Available MCP Tools

| Tool | Description |
| --- | --- |
| `ping_figma` | Check whether the Figma Desktop plugin is currently connected. |
| `get_selection` | Read the currently selected node(s) in Figma Desktop (layout, spacing, fills, strokes, effects, typography, bound variables). Supports optional `depth` (`1`–`12`, default `6`). |
| `get_node` | Read a specific node by `nodeId` (e.g. `"49:1260"`). Supports optional `depth` (`1`–`12`, default `6`). |
| `export_node` | Export a node as `SVG` or `PNG` (optional `scale` `1`–`4` for PNG, optional `outputPath` to write directly to disk). |
| `get_variables_and_styles` | Read all local Figma variables (colors, numbers, strings) and local text/effect styles in the open file. |

---

## Troubleshooting

- **Plugin says "Disconnected":** Make sure your MCP client has started the `figma-local` server, then click **Reconnect** in the plugin window.
- **"Figma Desktop plugin is not connected":** Ensure the **Figma Local MCP** plugin window is open in Figma Desktop and shows **Connected**.
- **Port `3055` already in use:** The server defaults to port `3055` (overridable via `FIGMA_BRIDGE_PORT`), and the plugin expects `http://localhost:3055` in `plugin/ui.html` and `plugin/manifest.json`. If you change the port, update it in all three places and rebuild.

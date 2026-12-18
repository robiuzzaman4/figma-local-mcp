# Figma Local MCP (`figmalocalmcp`)

A fast, standalone [Model Context Protocol (MCP)](https://modelcontextprotocol.io/) server and Figma Desktop plugin bridge written in Rust. It lets AI coding assistants (such as Antigravity, Claude Desktop, Cursor, or any stdio MCP client) read your live Figma selection, inspect nodes, export SVG/PNG assets, and read local variables and styles—without needing Figma's cloud REST API or personal access tokens.

## How It Works

1. Your MCP client launches `figmalocalmcp.exe` over **stdio**.
2. The server starts a local HTTP bridge on `http://localhost:3055`.
3. The **Figma Local MCP** plugin running inside **Figma Desktop** long-polls `http://localhost:3055` and executes read/export commands against your open Figma document.

---

## Quick Setup (Windows `.exe`)

### 1. Download & authenticate `figmalocalmcp.exe`
Download `figmalocalmcp.exe` from **GitHub Releases** (or from your dashboard at `https://figmalocalmcp.vercel.app`).

Run browser login once (includes a 7-day free trial):

```bash
figmalocalmcp.exe login
```

*(Or paste your license key directly: `figmalocalmcp.exe auth <YOUR_KEY>`.)*

### 2. Extract the Figma plugin & get your MCP config
Double-click `figmalocalmcp.exe` (if Windows SmartScreen prompts, click **More info → Run anyway**).

It automatically:
- Extracts `plugin/manifest.json`, `plugin/code.js`, and `plugin/ui.html` next to the `.exe`.
- Prints the exact `plugin/manifest.json` path and your ready-to-copy MCP client JSON config.

Press `Ctrl+C` to close the standalone preview before connecting your MCP client.

### 3. Connect your MCP client
Add `figma-local-mcp` to your MCP client configuration (e.g., Antigravity, Claude Desktop, or Cursor):

```json
{
  "mcpServers": {
    "figma-local-mcp": {
      "command": "C:/path/to/figmalocalmcp.exe"
    }
  }
}
```

Restart or reload your MCP client so it starts `figmalocalmcp.exe`.

### 4. Import & run the plugin in Figma Desktop
1. Open **Figma Desktop** and open any design file.
2. Go to **Plugins > Development > Import plugin from manifest...** and select the extracted `plugin/manifest.json`.
3. Run **Plugins > Development > Figma Local MCP**.
4. Keep the compact plugin window open (you can minimize it with the `⌃` button) while your AI assistant reads from Figma.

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

- **Plugin says "Disconnected":** Make sure your MCP client has started `figmalocalmcp.exe`, then click **Connect** in the plugin window.
- **"Figma Desktop plugin is not connected":** Ensure the **Figma Local MCP** plugin window is open in Figma Desktop and shows **Connected**.
- **Check bridge status:** Run `figmalocalmcp.exe status` in a terminal to see if `:3055` is online.

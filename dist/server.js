import { randomUUID } from "node:crypto";
import { mkdir, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { dirname } from "node:path";
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";
import { z } from "zod";
const PORT = Number(process.env.FIGMA_BRIDGE_PORT ?? 3055);
const REQUEST_TIMEOUT_MS = 15_000;
const LONG_POLL_TIMEOUT_MS = 25_000;
const commandQueue = [];
const pending = new Map();
let waitingPoll = null;
let lastSeenAt = 0;
function isPluginConnected() {
    return waitingPoll !== null || Date.now() - lastSeenAt < 35_000;
}
function sendJson(res, status, body) {
    res.writeHead(status, {
        "Content-Type": "application/json",
        "Access-Control-Allow-Origin": "*",
        "Access-Control-Allow-Methods": "GET, POST, OPTIONS",
        "Access-Control-Allow-Headers": "Content-Type",
    });
    res.end(JSON.stringify(body));
}
function readBody(req) {
    return new Promise((resolve, reject) => {
        let data = "";
        req.on("data", (chunk) => {
            data += chunk;
        });
        req.on("end", () => resolve(data));
        req.on("error", reject);
    });
}
function flushNextCommand() {
    if (!waitingPoll || commandQueue.length === 0)
        return;
    const cmd = commandQueue.shift();
    if (!cmd)
        return;
    const { res, timer } = waitingPoll;
    waitingPoll = null;
    clearTimeout(timer);
    lastSeenAt = Date.now();
    sendJson(res, 200, { command: cmd });
}
function startHttpBridge() {
    const httpServer = createServer(async (req, res) => {
        if (req.method === "OPTIONS") {
            res.writeHead(204, {
                "Access-Control-Allow-Origin": "*",
                "Access-Control-Allow-Methods": "GET, POST, OPTIONS",
                "Access-Control-Allow-Headers": "Content-Type",
            });
            res.end();
            return;
        }
        const url = req.url ?? "/";
        if (req.method === "GET" && url === "/health") {
            lastSeenAt = Date.now();
            sendJson(res, 200, { ok: true, runtime: "node" });
            return;
        }
        if (req.method === "GET" && url === "/poll") {
            lastSeenAt = Date.now();
            if (commandQueue.length > 0) {
                const cmd = commandQueue.shift();
                sendJson(res, 200, { command: cmd });
                return;
            }
            if (waitingPoll) {
                clearTimeout(waitingPoll.timer);
                sendJson(waitingPoll.res, 200, { idle: true });
            }
            const timer = setTimeout(() => {
                if (waitingPoll?.res === res) {
                    waitingPoll = null;
                    lastSeenAt = Date.now();
                    sendJson(res, 200, { idle: true });
                }
            }, LONG_POLL_TIMEOUT_MS);
            waitingPoll = { res, timer };
            req.on("close", () => {
                if (waitingPoll?.res === res) {
                    clearTimeout(waitingPoll.timer);
                    waitingPoll = null;
                }
            });
            return;
        }
        if (req.method === "POST" && url === "/result") {
            lastSeenAt = Date.now();
            try {
                const raw = await readBody(req);
                const msg = JSON.parse(raw);
                if (msg.id) {
                    const entry = pending.get(msg.id);
                    if (entry) {
                        clearTimeout(entry.timer);
                        pending.delete(msg.id);
                        if (msg.ok) {
                            entry.resolve(msg.result);
                        }
                        else {
                            entry.reject(new Error(msg.error ?? "Unknown Figma plugin error"));
                        }
                    }
                }
                sendJson(res, 200, { received: true });
            }
            catch (err) {
                sendJson(res, 400, {
                    error: err instanceof Error ? err.message : "Invalid JSON",
                });
            }
            return;
        }
        if (req.method === "POST" && url === "/disconnect") {
            lastSeenAt = 0;
            commandQueue.length = 0;
            sendJson(res, 200, { disconnected: true });
            return;
        }
        sendJson(res, 404, { error: "Not found" });
    });
    httpServer.on("listening", () => {
        console.error(`[figma-local-mcp] HTTP bridge listening on http://localhost:${PORT}`);
    });
    httpServer.on("error", (err) => {
        console.error(`[figma-local-mcp] HTTP bridge error: ${err.message}`);
    });
    httpServer.listen(PORT);
    return httpServer;
}
function callFigma(command, params = {}) {
    if (!isPluginConnected()) {
        return Promise.reject(new Error("Figma Desktop plugin is not connected. Open Figma Desktop and run Plugins > Development > Figma Local MCP."));
    }
    const id = randomUUID();
    return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
            pending.delete(id);
            reject(new Error(`Figma plugin request timed out after ${REQUEST_TIMEOUT_MS}ms (${command})`));
        }, REQUEST_TIMEOUT_MS);
        pending.set(id, {
            resolve: (val) => resolve(val),
            reject,
            timer,
        });
        commandQueue.push({ id, command, params });
        flushNextCommand();
    });
}
const server = new McpServer({
    name: "figma-local",
    version: "0.1.0",
});
server.tool("ping_figma", "Check whether the Figma Desktop local bridge plugin is currently connected.", {}, async () => {
    return {
        content: [
            {
                type: "text",
                text: JSON.stringify({
                    connected: isPluginConnected(),
                    bridgeUrl: `http://localhost:${PORT}`,
                    runtime: "node",
                }, null, 2),
            },
        ],
    };
});
server.tool("get_selection", "Read the currently selected node(s) in Figma Desktop, including layout, spacing, fills, strokes, effects, typography, and bound variables.", {
    depth: z
        .number()
        .int()
        .min(1)
        .max(12)
        .optional()
        .describe("Maximum child tree depth to serialize (default 6)."),
}, async ({ depth }) => {
    const result = await callFigma("get_selection", { depth: depth ?? 6 });
    return {
        content: [{ type: "text", text: JSON.stringify(result, null, 2) }],
    };
});
server.tool("get_node", "Read a specific Figma node by ID on the current document, including layout, spacing, colors, typography, and children.", {
    nodeId: z.string().min(1).describe('Figma node ID, e.g. "49:1260".'),
    depth: z
        .number()
        .int()
        .min(1)
        .max(12)
        .optional()
        .describe("Maximum child tree depth to serialize (default 6)."),
}, async ({ nodeId, depth }) => {
    const result = await callFigma("get_node", { nodeId, depth: depth ?? 6 });
    return {
        content: [{ type: "text", text: JSON.stringify(result, null, 2) }],
    };
});
server.tool("export_node", "Export a Figma node as SVG or PNG. Optionally saves directly to outputPath on disk.", {
    nodeId: z.string().min(1).describe('Figma node ID to export, e.g. "650:14144".'),
    format: z.enum(["SVG", "PNG"]).default("SVG").describe("Export format: SVG or PNG."),
    scale: z
        .number()
        .min(1)
        .max(4)
        .optional()
        .describe("PNG export scale (1 to 4, default 2). Ignored for SVG."),
    outputPath: z
        .string()
        .optional()
        .describe("Optional absolute file path to save the exported SVG/PNG."),
}, async ({ nodeId, format, scale, outputPath }) => {
    const result = await callFigma("export_node", { nodeId, format, scale: scale ?? 2 });
    if (outputPath) {
        await mkdir(dirname(outputPath), { recursive: true });
        if (result.format === "SVG" && result.svg !== undefined) {
            await writeFile(outputPath, result.svg, "utf8");
        }
        else if (result.format === "PNG" && result.base64 !== undefined) {
            await writeFile(outputPath, Buffer.from(result.base64, "base64"));
        }
        return {
            content: [
                {
                    type: "text",
                    text: JSON.stringify({
                        saved: true,
                        outputPath,
                        nodeId: result.nodeId,
                        name: result.name,
                        format: result.format,
                    }, null, 2),
                },
            ],
        };
    }
    if (result.format === "SVG") {
        return {
            content: [{ type: "text", text: result.svg ?? "" }],
        };
    }
    return {
        content: [
            {
                type: "image",
                data: result.base64 ?? "",
                mimeType: "image/png",
            },
        ],
    };
});
server.tool("get_variables_and_styles", "Read all local Figma variables (colors, numbers, strings) and local text/effect styles in the open file.", {}, async () => {
    const result = await callFigma("get_variables_and_styles");
    return {
        content: [{ type: "text", text: JSON.stringify(result, null, 2) }],
    };
});
async function main() {
    const httpServer = startHttpBridge();
    const transport = new StdioServerTransport();
    await server.connect(transport);
    console.error("[figma-local-mcp] MCP server running on stdio");
    let isShuttingDown = false;
    const shutdown = (reason) => {
        if (isShuttingDown)
            return;
        isShuttingDown = true;
        console.error(`[figma-local-mcp] Shutting down (${reason})...`);
        if (waitingPoll) {
            clearTimeout(waitingPoll.timer);
            try {
                sendJson(waitingPoll.res, 200, { idle: true });
            }
            catch {
                // Ignore errors if socket is already closed
            }
            waitingPoll = null;
        }
        for (const [id, req] of pending) {
            clearTimeout(req.timer);
            req.reject(new Error("Server shutting down"));
            pending.delete(id);
        }
        const forceExit = setTimeout(() => process.exit(0), 1000);
        forceExit.unref();
        httpServer.closeAllConnections?.();
        httpServer.close(() => {
            clearTimeout(forceExit);
            process.exit(0);
        });
    };
    process.on("SIGINT", () => shutdown("SIGINT"));
    process.on("SIGTERM", () => shutdown("SIGTERM"));
    process.stdin.on("end", () => shutdown("stdin end"));
    process.stdin.on("close", () => shutdown("stdin close"));
}
main().catch((err) => {
    console.error("[figma-local-mcp] Fatal error:", err);
    process.exit(1);
});

"use strict";
figma.showUI(__html__, { width: 268, height: 168 });
function rgbToHex(c, opacity = 1) {
    const r = Math.round(c.r * 255)
        .toString(16)
        .padStart(2, "0");
    const g = Math.round(c.g * 255)
        .toString(16)
        .padStart(2, "0");
    const b = Math.round(c.b * 255)
        .toString(16)
        .padStart(2, "0");
    if (opacity < 1) {
        const a = Math.round(opacity * 255)
            .toString(16)
            .padStart(2, "0");
        return `#${r}${g}${b}${a}`;
    }
    return `#${r}${g}${b}`;
}
function serializePaints(paints) {
    if (paints === figma.mixed)
        return "mixed";
    return paints
        .filter((p) => p.visible !== false)
        .map((p) => {
        var _a, _b;
        if (p.type === "SOLID") {
            return {
                type: p.type,
                color: rgbToHex(p.color, (_a = p.opacity) !== null && _a !== void 0 ? _a : 1),
                opacity: (_b = p.opacity) !== null && _b !== void 0 ? _b : 1,
            };
        }
        return { type: p.type };
    });
}
function serializeEffects(effects) {
    return effects
        .filter((e) => e.visible !== false)
        .map((e) => {
        var _a;
        if (e.type === "DROP_SHADOW" || e.type === "INNER_SHADOW") {
            return {
                type: e.type,
                color: rgbToHex(e.color, e.color.a),
                offset: e.offset,
                radius: e.radius,
                spread: (_a = e.spread) !== null && _a !== void 0 ? _a : 0,
            };
        }
        return { type: e.type, radius: "radius" in e ? e.radius : undefined };
    });
}
function serializeNode(node, depth) {
    const base = {
        id: node.id,
        name: node.name,
        type: node.type,
        visible: node.visible,
    };
    if ("x" in node && "y" in node) {
        base.x = Math.round(node.x * 100) / 100;
        base.y = Math.round(node.y * 100) / 100;
    }
    if ("width" in node && "height" in node) {
        base.width = Math.round(node.width * 100) / 100;
        base.height = Math.round(node.height * 100) / 100;
    }
    if ("opacity" in node && node.opacity !== 1) {
        base.opacity = node.opacity;
    }
    if ("cornerRadius" in node) {
        if (node.cornerRadius === figma.mixed && "topLeftRadius" in node) {
            base.cornerRadius = {
                topLeft: node.topLeftRadius,
                topRight: node.topRightRadius,
                bottomRight: node.bottomRightRadius,
                bottomLeft: node.bottomLeftRadius,
            };
        }
        else if (node.cornerRadius !== 0) {
            base.cornerRadius = node.cornerRadius;
        }
    }
    if ("fills" in node) {
        const fills = serializePaints(node.fills);
        if (fills === "mixed" || fills.length > 0)
            base.fills = fills;
    }
    if ("strokes" in node) {
        const strokes = serializePaints(node.strokes);
        if (strokes.length > 0) {
            base.strokes = strokes;
            if ("strokeWeight" in node && node.strokeWeight !== figma.mixed) {
                base.strokeWeight = node.strokeWeight;
            }
        }
    }
    if ("effects" in node && node.effects.length > 0) {
        base.effects = serializeEffects(node.effects);
    }
    if ("layoutMode" in node && node.layoutMode !== "NONE") {
        base.autoLayout = {
            layoutMode: node.layoutMode,
            primaryAxisAlignItems: node.primaryAxisAlignItems,
            counterAxisAlignItems: node.counterAxisAlignItems,
            itemSpacing: node.itemSpacing,
            paddingTop: node.paddingTop,
            paddingRight: node.paddingRight,
            paddingBottom: node.paddingBottom,
            paddingLeft: node.paddingLeft,
            layoutWrap: node.layoutWrap,
        };
    }
    if (node.type === "TEXT") {
        base.characters = node.characters;
        base.fontSize = node.fontSize === figma.mixed ? "mixed" : node.fontSize;
        base.fontName = node.fontName === figma.mixed ? "mixed" : node.fontName;
        base.lineHeight =
            node.lineHeight === figma.mixed ? "mixed" : node.lineHeight;
        base.letterSpacing =
            node.letterSpacing === figma.mixed ? "mixed" : node.letterSpacing;
        base.textAlignHorizontal = node.textAlignHorizontal;
    }
    if ("boundVariables" in node && node.boundVariables) {
        const keys = Object.keys(node.boundVariables);
        if (keys.length > 0) {
            base.boundVariables = node.boundVariables;
        }
    }
    if ("children" in node && depth > 0) {
        base.children = node.children.map((child) => serializeNode(child, depth - 1));
    }
    return base;
}
let resizeTimer;
let currentHeight = 168;
function animateResize(targetWidth, targetHeight) {
    if (resizeTimer) {
        clearTimeout(resizeTimer);
        resizeTimer = undefined;
    }
    const startHeight = currentHeight;
    const delta = targetHeight - startHeight;
    if (delta === 0) {
        figma.ui.resize(targetWidth, targetHeight);
        return;
    }
    const steps = 6;
    const stepMs = 12;
    let step = 0;
    const tick = () => {
        step += 1;
        const t = step / steps;
        // Cubic ease-out
        const eased = 1 - Math.pow(1 - t, 3);
        currentHeight = Math.round(startHeight + delta * eased);
        figma.ui.resize(targetWidth, currentHeight);
        if (step < steps) {
            resizeTimer = setTimeout(tick, stepMs);
        }
        else {
            currentHeight = targetHeight;
            resizeTimer = undefined;
        }
    };
    tick();
}
figma.ui.onmessage = async (msg) => {
    var _a, _b, _c;
    if (msg && "type" in msg && msg.type === "resize") {
        animateResize(msg.width, msg.height);
        return;
    }
    if (!msg || !("id" in msg) || !msg.id || !msg.command)
        return;
    try {
        const params = (_a = msg.params) !== null && _a !== void 0 ? _a : {};
        if (msg.command === "get_selection") {
            const depth = typeof params.depth === "number" ? params.depth : 6;
            const selection = figma.currentPage.selection;
            figma.ui.postMessage({
                id: msg.id,
                ok: true,
                result: {
                    page: figma.currentPage.name,
                    count: selection.length,
                    nodes: selection.map((node) => serializeNode(node, depth)),
                },
            });
            return;
        }
        if (msg.command === "get_node") {
            const nodeId = String((_b = params.nodeId) !== null && _b !== void 0 ? _b : "");
            const depth = typeof params.depth === "number" ? params.depth : 6;
            const node = await figma.getNodeByIdAsync(nodeId);
            if (!node || node.type === "DOCUMENT" || node.type === "PAGE") {
                throw new Error(`Scene node not found: ${nodeId}`);
            }
            figma.ui.postMessage({
                id: msg.id,
                ok: true,
                result: serializeNode(node, depth),
            });
            return;
        }
        if (msg.command === "export_node") {
            const nodeId = String((_c = params.nodeId) !== null && _c !== void 0 ? _c : "");
            const format = params.format === "PNG" ? "PNG" : "SVG";
            const scale = typeof params.scale === "number" ? params.scale : 2;
            const node = await figma.getNodeByIdAsync(nodeId);
            if (!node || !("exportAsync" in node)) {
                throw new Error(`Exportable node not found: ${nodeId}`);
            }
            const exportable = node;
            if (format === "SVG") {
                const bytes = await exportable.exportAsync({ format: "SVG" });
                const svg = String.fromCharCode(...bytes);
                figma.ui.postMessage({
                    id: msg.id,
                    ok: true,
                    result: {
                        nodeId: exportable.id,
                        name: exportable.name,
                        format: "SVG",
                        svg,
                    },
                });
            }
            else {
                const bytes = await exportable.exportAsync({
                    format: "PNG",
                    constraint: { type: "SCALE", value: scale },
                });
                figma.ui.postMessage({
                    id: msg.id,
                    ok: true,
                    result: {
                        nodeId: exportable.id,
                        name: exportable.name,
                        format: "PNG",
                        base64: figma.base64Encode(bytes),
                    },
                });
            }
            return;
        }
        if (msg.command === "get_variables_and_styles") {
            const [variables, collections, textStyles, effectStyles] = await Promise.all([
                figma.variables.getLocalVariablesAsync(),
                figma.variables.getLocalVariableCollectionsAsync(),
                figma.getLocalTextStylesAsync(),
                figma.getLocalEffectStylesAsync(),
            ]);
            figma.ui.postMessage({
                id: msg.id,
                ok: true,
                result: {
                    collections: collections.map((c) => ({
                        id: c.id,
                        name: c.name,
                        modes: c.modes,
                    })),
                    variables: variables.map((v) => ({
                        id: v.id,
                        name: v.name,
                        resolvedType: v.resolvedType,
                        valuesByMode: v.valuesByMode,
                    })),
                    textStyles: textStyles.map((s) => ({
                        id: s.id,
                        name: s.name,
                        fontName: s.fontName,
                        fontSize: s.fontSize,
                        lineHeight: s.lineHeight,
                        letterSpacing: s.letterSpacing,
                    })),
                    effectStyles: effectStyles.map((s) => ({
                        id: s.id,
                        name: s.name,
                        effects: serializeEffects(s.effects),
                    })),
                },
            });
            return;
        }
        throw new Error(`Unknown command: ${msg.command}`);
    }
    catch (err) {
        figma.ui.postMessage({
            id: msg.id,
            ok: false,
            error: err instanceof Error ? err.message : String(err),
        });
    }
};

// Tests [PROFILER-SHARED-LIBRARY-VSCODE] + [PROF-UI-MEMORY] + [PROF-UI-WEBVIEW]
// against the exact production bundler configuration.
//
// Proves the shipped production bundle's inline webview scripts actually execute
// and draw the Memory Timeline, allocations, leaks, retention graph and flame
// graph — catching esbuild minification bugs that rename `.toString()`-embedded
// helpers (such as `sizeCanvasToDevicePixels`) and leave the canvas blank.
import assert from 'node:assert/strict';
import test from 'node:test';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { runInNewContext } from 'node:vm';
import { extensionBuildOptions } from '../../../src/editors/vscode/esbuild-options.mjs';

const requireFromVscode = createRequire(new URL('../../../src/editors/vscode/package.json', import.meta.url));
const { build } = requireFromVscode('esbuild');

const vscodeStub = {
    workspace: {
        getConfiguration: () => ({ get: () => undefined }),
    },
    Uri: {
        file: (fsPath) => ({ fsPath, toString: () => `file://${fsPath}` }),
    },
};

async function loadProductionWebviews() {
    const result = await build({
        ...extensionBuildOptions(true),
        write: false,
        logLevel: 'silent',
        absWorkingDir: fileURLToPath(new URL('../../../src/editors/vscode/', import.meta.url)),
        entryPoints: [fileURLToPath(new URL('./fixtures/profiler-webviews.mjs', import.meta.url))],
        nodePaths: [fileURLToPath(new URL('../../../src/editors/vscode/node_modules/', import.meta.url))],
    });
    const code = result.outputFiles.find((file) => file.path.endsWith('.js')).text;
    const mod = { exports: {} };
    runInNewContext(code, {
        module: mod,
        exports: mod.exports,
        require: (id) => (id === 'vscode' ? vscodeStub : requireFromVscode(id)),
        Buffer,
        process,
        URL,
    });
    return mod.exports;
}

function extractInlineScript(html) {
    const match = /<script nonce="[^"]+">(?<body>[\s\S]*)<\/script>/u.exec(html);
    assert.ok(match?.groups?.body, 'webview HTML must contain a nonce-gated inline script');
    return match.groups.body;
}

function createRecordingCanvas() {
    const calls = {
        bezierCurveTo: 0,
        arc: 0,
        stroke: 0,
        fill: 0,
        setTransform: 0,
        texts: [],
    };
    const ctx = new Proxy(
        {
            fillStyle: '',
            strokeStyle: '',
            lineWidth: 1,
            font: '',
            textAlign: 'start',
            textBaseline: 'alphabetic',
            bezierCurveTo: () => { calls.bezierCurveTo += 1; },
            arc: () => { calls.arc += 1; },
            stroke: () => { calls.stroke += 1; },
            fill: () => { calls.fill += 1; },
            setTransform: () => { calls.setTransform += 1; },
            fillText: (text, x, y) => { calls.texts.push({ text: String(text), x, y }); },
            createLinearGradient: () => ({ addColorStop: () => {} }),
            measureText: (text) => ({ width: String(text).length * 7 }),
        },
        {
            get: (target, key) => (key in target ? target[key] : () => {}),
        },
    );
    const canvas = {
        width: 0,
        height: 0,
        clientWidth: 800,
        style: {},
        parentElement: { clientWidth: 824 },
        getContext: () => ctx,
        addEventListener: () => {},
        getBoundingClientRect: () => ({ left: 0, top: 0, width: 800, height: 200 }),
    };
    return { canvas, calls };
}

function createElementStub() {
    const children = [];
    return {
        textContent: '',
        innerHTML: '',
        className: '',
        hidden: false,
        style: {},
        children,
        addEventListener: () => {},
        appendChild: (child) => { children.push(child); },
    };
}

function runDashboardScript(html) {
    const script = extractInlineScript(html);
    const { canvas, calls } = createRecordingCanvas();
    const elements = new Map([['timeline-canvas', canvas]]);
    const getElement = (id) => {
        if (!elements.has(id)) {
            elements.set(id, createElementStub());
        }
        return elements.get(id);
    };
    runInNewContext(script, {
        acquireVsCodeApi: () => ({ postMessage: () => {} }),
        devicePixelRatio: 2,
        document: {
            documentElement: {},
            getElementById: getElement,
            createElement: () => createElementStub(),
        },
        getComputedStyle: () => ({ getPropertyValue: () => '#42b89d' }),
        window: { addEventListener: () => {}, devicePixelRatio: 2 },
    });
    return { calls, elements };
}

function growingSnapshot() {
    return {
        memorySessionId: 'mem-prod-1',
        snapshotId: 'snap-3',
        currentMemory: 58_400_000,
        peakMemory: 62_700_000,
        gcObjects: 640_500,
        gcCounts: [12, 4, 1],
        generationSizes: [
            { name: 'Gen 0', size: 0 },
            { name: 'Gen 1', size: 705_638 },
            { name: 'Gen 2', size: 56_518_246 },
        ],
        topAllocations: [
            { file: '/app/Cache.fs', line: 42, size: 12_000_000, count: 4000, typeName: 'System.Byte[]' },
        ],
        timeline: [
            { timestamp: 1, currentMemory: 20_000_000, peakMemory: 22_000_000, gcObjects: 200_000 },
            { timestamp: 5, currentMemory: 40_000_000, peakMemory: 42_000_000, gcObjects: 420_000 },
            { timestamp: 10, currentMemory: 58_400_000, peakMemory: 62_700_000, gcObjects: 640_500 },
        ],
        heapProfilePath: '/tmp/sample.heapprofile',
    };
}

function growingDiff() {
    return {
        totalGrowth: 38_400_000,
        totalFreed: 0,
        netGrowth: 38_400_000,
        grownAllocations: [],
        suspectedLeaks: [
            {
                file: '/app/Cache.fs',
                line: 42,
                typeName: 'System.Byte[]',
                sizeGrowth: 12_000_000,
                countGrowth: 4000,
                confidence: 'high',
                reason: 'Retained across snapshots',
            },
        ],
    };
}

test('production bundle memory dashboard draws the timeline, allocations, and leaks', async () => {
    const { buildMemoryDashboardHtml } = await loadProductionWebviews();
    const html = buildMemoryDashboardHtml(growingSnapshot(), growingDiff());
    const { calls, elements } = runDashboardScript(html);

    assert.ok(calls.setTransform >= 1, 'timeline canvas must be HiDPI-scaled by sizeCanvasToDevicePixels');
    assert.ok(calls.bezierCurveTo >= 2, 'timeline must draw the memory curve across snapshots');
    assert.equal(calls.arc, 3, 'timeline must plot one point per snapshot');
    assert.ok(
        calls.texts.some((t) => t.text.includes('STEADY GROWTH')),
        'timeline must draw the steady-growth leak indicator across 3 rising snapshots',
    );
    assert.equal(elements.get('alloc-body').children.length, 1, 'top allocations table must render after timeline');
    assert.equal(elements.get('leak-list').children.length, 1, 'suspected leaks list must render after timeline');
});

test('production bundle memory dashboard draws empty-timeline guidance for a single snapshot', async () => {
    const { buildMemoryDashboardHtml } = await loadProductionWebviews();
    const single = {
        ...growingSnapshot(),
        timeline: [{ timestamp: 1, currentMemory: 20_000_000, peakMemory: 22_000_000, gcObjects: 200_000 }],
    };
    const html = buildMemoryDashboardHtml(single);
    const { calls } = runDashboardScript(html);

    assert.ok(
        calls.texts.some((t) => t.text.includes('Take multiple snapshots to see the timeline')),
        'single-snapshot timeline must draw its guidance message instead of staying blank',
    );
});

test('production bundle retention graph script executes and draws nodes', async () => {
    const { buildRefGraphHtml } = await loadProductionWebviews();
    const html = buildRefGraphHtml({
        targetType: 'System.Byte[]',
        maxDepth: 5,
        maxNodes: 20,
        script: '',
        graph: {
            nodes: [
                { id: 1, type: 'GCRoot', size: 0, repr: 'static cache', depth: 0, isTarget: false, isRoot: true },
                { id: 2, type: 'System.Byte[]', size: 12_000_000, repr: 'byte[12000000]', depth: 1, isTarget: true },
            ],
            edges: [{ from: 1, to: 2, label: 'items' }],
            cycles: [],
        },
    });
    const script = extractInlineScript(html);
    const { canvas, calls } = createRecordingCanvas();
    runInNewContext(script, {
        document: {
            documentElement: {},
            getElementById: () => canvas,
            createElement: () => createElementStub(),
            body: { appendChild: () => {} },
        },
        getComputedStyle: () => ({ getPropertyValue: () => '#42b89d' }),
        window: { addEventListener: () => {}, devicePixelRatio: 2 },
    });
    assert.ok(calls.setTransform >= 1, 'retention graph must HiDPI-scale its canvas');
    assert.ok(calls.texts.length > 0, 'retention graph must draw node labels');
});

test('production bundle flame graph script defines sizeCanvasToDevicePixels by name', async () => {
    const { FLAME_SCRIPT } = await loadProductionWebviews();
    assert.ok(
        FLAME_SCRIPT.includes('function sizeCanvasToDevicePixels('),
        'flame graph script must preserve sizeCanvasToDevicePixels function name in production bundle',
    );
    assert.ok(
        FLAME_SCRIPT.includes('function fitLabelText('),
        'flame graph script must preserve fitLabelText function name in production bundle',
    );
});

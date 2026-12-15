// Tests [TUTORIAL-PANEL] + [TUTORIAL-PANEL-FILM-REPORT]: the panel's own script, over a stub
// page and a clock the test moves. A film whose load fails is loaded again before the panel
// gives up: one dropped request must not hide the film from someone who is online.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { runInNewContext } from 'node:vm';

const ORIGIN = 'https://sharplsp.dev';
const script = await readFile(new URL('../../editors/vscode/media/tutorial/panel.js', import.meta.url), 'utf8');

class StubElement extends EventTarget {
    dataset = {};
    attributes = new Set();
    children = [];
    isConnected = false;
    loads = 0;
    error = null;
    muted = false;
    src = '';
    currentSrc = '';
    setAttribute(name) { this.attributes.add(name); }
    removeAttribute(name) { this.attributes.delete(name); }
    toggleAttribute(name, on) { on ? this.attributes.add(name) : this.attributes.delete(name); }
    append(...nodes) { this.children.push(...nodes); }
    replaceChildren(...nodes) {
        for (const child of this.children) child.isConnected = false;
        for (const node of nodes) node.isConnected = true;
        this.children = nodes;
    }
    load() { this.loads += 1; }
}

/** The panel's script running over a stub page: what it posted, and its pending timers. */
function openPanel() {
    const byId = new Map();
    const posted = [];
    const timers = [];
    const window = Object.assign(new EventTarget(), { origin: 'vscode-webview://panel' });
    const document = Object.assign(new EventTarget(), {
        body: { dataset: { filmOrigins: ORIGIN } },
        createElement: () => new StubElement(),
        getElementById: (id) => byId.get(id) ?? byId.set(id, new StubElement()).get(id),
    });
    byId.set('offline', new StubElement());
    byId.get('offline').setAttribute('hidden');
    runInNewContext(script, {
        window,
        document,
        URL,
        HTMLVideoElement: StubElement,
        Element: StubElement,
        acquireVsCodeApi: () => ({ postMessage: (message) => posted.push(message) }),
        setTimeout: (run, delay) => timers.push({ run, delay }),
    });
    const show = (film) => {
        const current = { title: film, instruction: '', opensFile: false, film: { video: `${ORIGIN}/${film}.mp4`, start: 0 } };
        const event = Object.assign(new Event('message'), {
            origin: window.origin,
            data: { type: 'view', view: { languages: [], steps: [], current } },
        });
        window.dispatchEvent(event);
        return document.getElementById('film').children[0];
    };
    return {
        show,
        timers,
        reports: () => posted.filter((message) => message.type === 'film'),
        offlineShown: () => !byId.get('offline').attributes.has('hidden'),
    };
}

function fail(video) {
    video.error = { code: 4, message: 'Format error' };
    video.dispatchEvent(new Event('error'));
}

test('a film whose first load fails is loaded again and plays', () => {
    const panel = openPanel();
    const video = panel.show('hover');
    fail(video);
    assert.equal(panel.offlineShown(), false, 'one failure is not being offline');
    assert.deepEqual([panel.reports().at(-1).state, panel.reports().at(-1).detail], ['loading', 'MediaError 4: Format error'], 'the failure is reported, not hidden');
    assert.deepEqual(panel.timers.map((timer) => timer.delay), [500]);
    assert.equal(video.loads, 0, 'not before the wait');
    panel.timers[0].run();
    assert.equal(video.loads, 1);
    video.error = null;
    video.dispatchEvent(new Event('loadedmetadata'));
    assert.deepEqual([panel.reports().at(-1).state, panel.reports().at(-1).detail], ['ready', '']);
    assert.equal(panel.offlineShown(), false);
});

test('a film that keeps failing is given up on after three retries', () => {
    const panel = openPanel();
    const video = panel.show('hover');
    for (let failure = 0; failure < 4; failure += 1) {
        fail(video);
        panel.timers[failure]?.run();
    }
    assert.deepEqual(panel.timers.map((timer) => timer.delay), [500, 2000, 5000], 'each wait is longer, and they end');
    assert.equal(video.loads, 3);
    assert.deepEqual(panel.reports().map((report) => report.state), ['loading', 'loading', 'loading', 'loading', 'error']);
    assert.equal(panel.offlineShown(), true, 'the instructions stand in for the film');
});

test('a film the panel has moved on from is never loaded again', () => {
    const panel = openPanel();
    const first = panel.show('hover');
    fail(first);
    const second = panel.show('navigation');
    panel.timers[0].run();
    assert.notEqual(first, second);
    assert.equal(first.loads, 0, 'the replaced film stays gone');
    assert.equal(second.loads, 0, 'the film on show is left alone');
});

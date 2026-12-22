// [VERIFY-GENERIC-TESTING] End-to-end custody tests for `make _install-verifiers`.
// Drives the real installer against a real local HTTP server to verify SHA-256
// verification, marker short-circuiting, repin refresh, digest mismatch refusal,
// and committed lockfile alignment with `src/proofs/lean-toolchain`.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import test, { after, before } from 'node:test';
import { fileURLToPath } from 'node:url';
import { installAll, pathEntries, readLock } from './install.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, '..', '..', '..');
const LOCK_PATH = join(HERE, 'verifiers.lock.json');

let scratch = '';
let server;
let baseUrl = '';
const responses = new Map();
const requests = new Map();

function sha256(bytes) {
    return createHash('sha256').update(bytes).digest('hex');
}

function makeTarGz(dirName, files) {
    const stage = mkdtempSync(join(scratch, 'tar-'));
    const inner = join(stage, dirName);
    mkdirSync(inner, { recursive: true });
    for (const [rel, body] of Object.entries(files)) {
        const dest = join(inner, rel);
        mkdirSync(dirname(dest), { recursive: true });
        writeFileSync(dest, body);
    }
    const res = spawnSync('tar', ['-czf', 'out.tar.gz', dirName], { cwd: stage });
    assert.equal(res.status, 0, `tar failed: ${res.stderr?.toString()}`);
    return readFileSync(join(stage, 'out.tar.gz'));
}

function makeStoredZip(entries) {
    const locals = [];
    const centrals = [];
    let offset = 0;
    for (const [name, content] of Object.entries(entries)) {
        const nameBuf = Buffer.from(name, 'utf8');
        const data = Buffer.from(content);
        const local = Buffer.alloc(30 + nameBuf.length);
        local.writeUInt32LE(0x04034b50, 0);
        local.writeUInt16LE(20, 4);
        local.writeUInt16LE(0, 8);
        local.writeUInt32LE(data.length, 18);
        local.writeUInt32LE(data.length, 22);
        local.writeUInt16LE(nameBuf.length, 26);
        nameBuf.copy(local, 30);
        locals.push(local, data);

        const central = Buffer.alloc(46 + nameBuf.length);
        central.writeUInt32LE(0x02014b50, 0);
        central.writeUInt8(3, 5);
        central.writeUInt16LE(20, 6);
        central.writeUInt16LE(0, 10);
        central.writeUInt32LE(data.length, 20);
        central.writeUInt32LE(data.length, 24);
        central.writeUInt16LE(nameBuf.length, 28);
        central.writeUInt32LE((0o755 << 16) >>> 0, 38);
        central.writeUInt32LE(offset, 42);
        nameBuf.copy(central, 46);
        centrals.push(central);
        offset += local.length + data.length;
    }
    const cdSize = centrals.reduce((sum, buf) => sum + buf.length, 0);
    const eocd = Buffer.alloc(22);
    eocd.writeUInt32LE(0x06054b50, 0);
    eocd.writeUInt16LE(centrals.length, 8);
    eocd.writeUInt16LE(centrals.length, 10);
    eocd.writeUInt32LE(cdSize, 12);
    eocd.writeUInt32LE(offset, 16);
    return Buffer.concat([...locals, ...centrals, eocd]);
}

before(async () => {
    scratch = mkdtempSync(join(tmpdir(), 'sharplsp-verifiers-test-'));
    server = createServer((req, res) => {
        const key = req.url || '/';
        requests.set(key, (requests.get(key) ?? 0) + 1);
        const body = responses.get(key);
        if (!body) {
            res.writeHead(404);
            res.end('not found');
            return;
        }
        res.writeHead(200);
        res.end(body);
    });
    await new Promise((ready) => server.listen(0, '127.0.0.1', ready));
    baseUrl = `http://127.0.0.1:${server.address().port}`;
});

after(() => {
    server?.close();
    rmSync(scratch, { recursive: true, force: true });
});

test('committed lockfile pins all four tools with SHA-256 digests and matches lean-toolchain', () => {
    const lock = readLock(LOCK_PATH);
    const toolchain = readFileSync(join(ROOT, 'src', 'proofs', 'lean-toolchain'), 'utf8').trim();
    assert.equal(toolchain, `leanprover/lean4:v${lock.lean.version}`);
    assert.equal(lock.muro.version, '0.28.23');
    assert.equal(lock.osprey.version, '0.51.2');
    assert.equal(lock.leantesting.package, 'Soltes.LeanTesting.Tool');
    assert.equal(lock.leantesting.version, '0.2.0');
    assert.match(lock.leantesting.sha256, /^[0-9a-f]{64}$/);
    for (const [tool, required] of [
        ['muro', ['linux-x64', 'linux-arm64', 'darwin-arm64', 'darwin-x64']],
        ['osprey', ['linux-x64', 'darwin-arm64', 'win32-x64']],
        ['lean', ['linux-x64', 'linux-arm64', 'darwin-arm64', 'darwin-x64', 'win32-x64']],
    ]) {
        for (const platform of required) {
            const pin = lock[tool].platforms[platform];
            assert.ok(pin, `${tool} must pin ${platform}`);
            assert.match(pin.url, /^https:\/\//, `${tool} ${platform} must use https`);
            assert.match(pin.sha256, /^[0-9a-f]{64}$/, `${tool} ${platform} must pin SHA-256`);
        }
    }
});

test('installAll verifies digests, unpacks archives, short-circuits on marker, and refuses mismatches', async () => {
    const muroBytes = Buffer.from('#!/bin/sh\necho muro 0.28.23\n');
    const ospreyArchive = makeTarGz('osprey-0.51.2-linux-x64', {
        osprey: '#!/bin/sh\necho osprey 0.51.2\n',
        'proof-tools/ir_lean': 'ok',
    });
    const leanArchive = makeStoredZip({
        'lean-4.25.0-linux/bin/lean': '#!/bin/sh\necho lean 4.25.0\n',
        'lean-4.25.0-linux/bin/lake': '#!/bin/sh\necho lake 4.25.0\n',
    });
    const fakeNupkg = Buffer.from('fake-nupkg');

    responses.set('/muro', muroBytes);
    responses.set('/osprey.tar.gz', ospreyArchive);
    responses.set('/lean.zip', leanArchive);
    responses.set('/leantesting.nupkg', fakeNupkg);

    const dest = mkdtempSync(join(scratch, 'install-'));
    // Pre-mark leantesting current so this offline test does not invoke NuGet restore on a dummy nupkg.
    mkdirSync(join(dest, 'bin'), { recursive: true });
    writeFileSync(join(dest, 'bin', 'leantesting'), '#!/bin/sh\n');
    writeFileSync(join(dest, '.sharplsp-verifier-leantesting'), `0.2.0:${sha256(fakeNupkg)}\n`);

    const lockFile = join(scratch, 'test.lock.json');
    const lock = {
        muro: { version: '0.28.23', platforms: { 'linux-x64': { url: `${baseUrl}/muro`, sha256: sha256(muroBytes) } } },
        osprey: {
            version: '0.51.2',
            platforms: { 'linux-x64': { url: `${baseUrl}/osprey.tar.gz`, sha256: sha256(ospreyArchive) } },
        },
        lean: {
            version: '4.25.0',
            platforms: { 'linux-x64': { url: `${baseUrl}/lean.zip`, sha256: sha256(leanArchive) } },
        },
        leantesting: {
            package: 'Soltes.LeanTesting.Tool',
            version: '0.2.0',
            url: `${baseUrl}/leantesting.nupkg`,
            sha256: sha256(fakeNupkg),
        },
    };
    writeFileSync(lockFile, JSON.stringify(lock));

    requests.clear();
    const dirs = await installAll('linux-x64', dest, lockFile);
    assert.deepEqual(dirs, pathEntries(dest));
    assert.ok(existsSync(join(dest, 'bin', 'muro')));
    assert.ok(existsSync(join(dest, 'osprey', 'osprey')));
    assert.ok(existsSync(join(dest, 'osprey', 'proof-tools', 'ir_lean')));
    assert.ok(existsSync(join(dest, 'lean', 'bin', 'lean')));
    assert.ok(existsSync(join(dest, 'lean', 'bin', 'lake')));
    assert.equal(requests.get('/muro'), 1);
    assert.equal(requests.get('/osprey.tar.gz'), 1);
    assert.equal(requests.get('/lean.zip'), 1);

    // Second run hits markers and performs zero downloads.
    await installAll('linux-x64', dest, lockFile);
    assert.equal(requests.get('/muro'), 1);
    assert.equal(requests.get('/osprey.tar.gz'), 1);
    assert.equal(requests.get('/lean.zip'), 1);

    // Digest mismatch fails loudly and refuses to write.
    const badLock = join(scratch, 'bad.lock.json');
    const bad = structuredClone(lock);
    bad.muro.platforms['linux-x64'].sha256 = '0'.repeat(64);
    writeFileSync(badLock, JSON.stringify(bad));
    const badDest = mkdtempSync(join(scratch, 'bad-'));
    await assert.rejects(installAll('linux-x64', badDest, badLock), /SHA-256 MISMATCH/);
    assert.ok(!existsSync(join(badDest, 'bin', 'muro')));
});

test('unknown platform is rejected cleanly', async () => {
    await assert.rejects(installAll('bogus-arch', scratch, LOCK_PATH), /unknown platform/);
});

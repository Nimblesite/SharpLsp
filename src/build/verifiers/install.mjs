#!/usr/bin/env node
// Implements [VERIFY-GENERIC-TESTING]: installs the four pinned, checksum-verified
// formal verification tools (Muro, Osprey, Lean 4, LeanTesting) into one directory
// across Linux, macOS and Windows. Every download is SHA-256 verified before it is
// written or unpacked, and each tool short-circuits on its lock-digest marker so
// cached CI runs and repeated local calls finish without network work.
import { spawnSync } from 'node:child_process';
import {
    chmodSync,
    existsSync,
    mkdirSync,
    mkdtempSync,
    readdirSync,
    readFileSync,
    renameSync,
    rmSync,
    writeFileSync,
} from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { fetchPinned, unpack } from '../download/pinned.mjs';
import { extract as extractZip } from '../packaging/unzip.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const SUPPORTED_PLATFORMS = new Set([
    'linux-x64',
    'linux-arm64',
    'darwin-arm64',
    'darwin-x64',
    'win32-x64',
    'win32-arm64',
]);

/** Default installation root (`~/.sharplsp/verifiers`). */
export function defaultRoot() {
    return process.env.SHARPLSP_VERIFIERS_DIR || join(homedir(), '.sharplsp', 'verifiers');
}

/** Directories under `root` to prepend onto `PATH`. */
export function pathEntries(root) {
    return [join(root, 'bin'), join(root, 'osprey'), join(root, 'lean', 'bin')];
}

/** Read the committed lock file (or test override via `SHARPLSP_VERIFIERS_LOCK`). */
export function readLock(lockPath = process.env.SHARPLSP_VERIFIERS_LOCK || join(HERE, 'verifiers.lock.json')) {
    return JSON.parse(readFileSync(lockPath, 'utf8'));
}

function exe(platform, name) {
    return platform.startsWith('win32-') ? `${name}.exe` : name;
}

function markerPath(root, tool) {
    return join(root, `.sharplsp-verifier-${tool}`);
}

function isCurrent(root, tool, binaryPath, stamp) {
    const marker = markerPath(root, tool);
    return existsSync(binaryPath) && existsSync(marker) && readFileSync(marker, 'utf8').trim() === stamp;
}

function writeMarker(root, tool, stamp) {
    mkdirSync(root, { recursive: true });
    writeFileSync(markerPath(root, tool), `${stamp}\n`);
}

async function installMuro(lock, platform, root) {
    const pin = lock.muro.platforms?.[platform];
    if (!pin) {
        console.warn(`verifiers: muro ${lock.muro.version} has no upstream binary for '${platform}' - skipping`);
        return false;
    }
    const stamp = `${lock.muro.version}:${pin.sha256}`;
    const dest = join(root, 'bin', exe(platform, 'muro'));
    if (isCurrent(root, 'muro', dest, stamp)) {
        console.log(`verifiers: muro ${lock.muro.version} already installed at ${dest}`);
        return true;
    }
    const bytes = await fetchPinned(`muro ${platform}`, pin.url, pin.sha256);
    mkdirSync(dirname(dest), { recursive: true });
    writeFileSync(dest, bytes);
    chmodSync(dest, 0o755);
    writeMarker(root, 'muro', stamp);
    console.log(`verifiers: installed muro ${lock.muro.version} to ${dest}`);
    return true;
}

async function installOsprey(lock, platform, root) {
    const pin = lock.osprey.platforms?.[platform];
    if (!pin) {
        console.warn(`verifiers: osprey ${lock.osprey.version} has no upstream archive for '${platform}' - skipping`);
        return false;
    }
    const stamp = `${lock.osprey.version}:${pin.sha256}`;
    const destDir = join(root, 'osprey');
    const binary = join(destDir, exe(platform, 'osprey'));
    if (isCurrent(root, 'osprey', binary, stamp)) {
        console.log(`verifiers: osprey ${lock.osprey.version} already installed at ${binary}`);
        return true;
    }
    const bytes = await fetchPinned(`osprey ${platform}`, pin.url, pin.sha256);
    unpack('osprey', bytes, destDir, ['--strip-components=1']);
    if (!existsSync(binary)) {
        throw new Error(`verifiers: osprey archive for ${platform} contained no ${binary}`);
    }
    chmodSync(binary, 0o755);
    writeMarker(root, 'osprey', stamp);
    console.log(`verifiers: installed osprey ${lock.osprey.version} to ${binary}`);
    return true;
}

async function installLean(lock, platform, root) {
    const pin = lock.lean.platforms?.[platform];
    if (!pin) {
        console.warn(`verifiers: lean ${lock.lean.version} has no upstream archive for '${platform}' - skipping`);
        return false;
    }
    const stamp = `${lock.lean.version}:${pin.sha256}`;
    const destDir = join(root, 'lean');
    const binary = join(destDir, 'bin', exe(platform, 'lean'));
    if (isCurrent(root, 'lean', binary, stamp)) {
        console.log(`verifiers: lean ${lock.lean.version} already installed at ${binary}`);
        return true;
    }
    const bytes = await fetchPinned(`lean ${platform}`, pin.url, pin.sha256);
    const stage = mkdtempSync(join(tmpdir(), 'sharplsp-lean-'));
    try {
        extractZip(bytes, stage);
        const top = readdirSync(stage).filter((entry) => !entry.startsWith('.'));
        const extracted = top.length === 1 && existsSync(join(stage, top[0], 'bin')) ? join(stage, top[0]) : stage;
        rmSync(destDir, { recursive: true, force: true });
        mkdirSync(dirname(destDir), { recursive: true });
        renameSync(extracted, destDir);
    } finally {
        rmSync(stage, { recursive: true, force: true });
    }
    if (!existsSync(binary)) {
        throw new Error(`verifiers: lean archive for ${platform} contained no ${binary}`);
    }
    chmodSync(binary, 0o755);
    const lake = join(destDir, 'bin', exe(platform, 'lake'));
    if (existsSync(lake)) chmodSync(lake, 0o755);
    writeMarker(root, 'lean', stamp);
    console.log(`verifiers: installed lean ${lock.lean.version} to ${binary}`);
    return true;
}

function resolveDotnet(platform) {
    const root = process.env.SHARPLSP_DOTNET_ROOT || process.env.DOTNET_ROOT;
    if (root) {
        const candidate = join(root, exe(platform, 'dotnet'));
        if (existsSync(candidate)) return candidate;
    }
    return exe(platform, 'dotnet');
}

async function installLeanTesting(lock, platform, root) {
    const pin = lock.leantesting;
    const stamp = `${pin.version}:${pin.sha256}`;
    const binDir = join(root, 'bin');
    const binary = join(binDir, exe(platform, 'leantesting'));
    if (isCurrent(root, 'leantesting', binary, stamp)) {
        console.log(`verifiers: leantesting ${pin.version} already installed at ${binary}`);
        return true;
    }
    const bytes = await fetchPinned('leantesting nupkg', pin.url, pin.sha256);
    const feed = mkdtempSync(join(tmpdir(), 'sharplsp-leantesting-'));
    try {
        const nupkgName = `${pin.package.toLowerCase()}.${pin.version}.nupkg`;
        writeFileSync(join(feed, nupkgName), bytes);
        mkdirSync(binDir, { recursive: true });
        const dotnet = resolveDotnet(platform);
        const args = [
            'tool',
            'update',
            pin.package,
            '--version',
            pin.version,
            '--tool-path',
            binDir,
            '--add-source',
            feed,
            '--ignore-failed-sources',
        ];
        const run = spawnSync(dotnet, args, { stdio: 'inherit' });
        if (run.error) throw new Error(`verifiers: dotnet tool install failed: ${run.error.message}`);
        if (run.status !== 0) throw new Error(`verifiers: dotnet tool install exited ${run.status}`);
    } finally {
        rmSync(feed, { recursive: true, force: true });
    }
    if (!existsSync(binary)) {
        throw new Error(`verifiers: leantesting binary missing after install at ${binary}`);
    }
    writeMarker(root, 'leantesting', stamp);
    console.log(`verifiers: installed leantesting ${pin.version} to ${binary}`);
    return true;
}

/** Install all pinned verification tools for `platform` into `root`. */
export async function installAll(
    platform = `${process.platform}-${process.arch}`,
    root = defaultRoot(),
    lockPath,
) {
    if (!SUPPORTED_PLATFORMS.has(platform)) {
        throw new Error(`verifiers: unknown platform '${platform}'`);
    }
    const lock = readLock(lockPath);
    await installMuro(lock, platform, root);
    await installOsprey(lock, platform, root);
    await installLean(lock, platform, root);
    await installLeanTesting(lock, platform, root);
    return pathEntries(root);
}

const invokedDirectly = process.argv[1] && resolve(process.argv[1]) === resolve(fileURLToPath(import.meta.url));
if (invokedDirectly) {
    const args = process.argv.slice(2);
    if (args.includes('--print-paths')) {
        for (const dir of pathEntries(defaultRoot())) console.log(dir);
    } else {
        const platform = args[0] ?? `${process.platform}-${process.arch}`;
        installAll(platform).catch((error) => {
            console.error(error.message);
            process.exit(1);
        });
    }
}

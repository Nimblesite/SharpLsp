#!/usr/bin/env node
// Implements [DIST-CI-SMOKE] and [DIST-CI-VSIX-SHARDS].
//
// The one zip reader every build, CI and release step uses, on every OS. `unzip`
// is not on every runner image: the windows-2025 image dropped it, and each step
// that listed or unpacked a VSIX or a release archive failed there. Node is on
// all of them, so the archive is read here from its central directory.
//
// Usage:
//   node src/build/packaging/unzip.mjs list <archive>             -> one entry path per line
//   node src/build/packaging/unzip.mjs extract <archive> <dir>    -> unpack into <dir>
import { chmodSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, isAbsolute, join, normalize, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { inflateRawSync } from "node:zlib";
import { runMain } from "../vsix/run-main.mjs";

const END_OF_DIRECTORY = 0x06054b50;
const DIRECTORY_ENTRY = 0x02014b50;
const LOCAL_ENTRY = 0x04034b50;
/** A size or offset of all ones means the real one is in a zip64 record. */
const ZIP64 = 0xffffffff;
const STORED = 0;
const DEFLATED = 8;
/** The host that wrote an entry's attributes, when they are POSIX mode bits. */
const UNIX_HOST = 3;

/** Where the end-of-central-directory record starts: it is last, before an optional comment. */
function endOfDirectory(archive) {
    for (let at = archive.length - 22; at >= Math.max(0, archive.length - 22 - 0xffff); at--) {
        if (archive.readUInt32LE(at) === END_OF_DIRECTORY) return at;
    }
    throw new Error("not a zip archive: no end-of-central-directory record");
}

/** One central-directory entry, and the offset of the next. */
function entryAt(archive, at) {
    if (archive.readUInt32LE(at) !== DIRECTORY_ENTRY) throw new Error(`corrupt zip: no directory entry at ${at}`);
    const nameLength = archive.readUInt16LE(at + 28);
    const entry = {
        name: archive.toString("utf8", at + 46, at + 46 + nameLength),
        method: archive.readUInt16LE(at + 10),
        packed: archive.readUInt32LE(at + 20),
        size: archive.readUInt32LE(at + 24),
        mode: archive.readUInt8(at + 5) === UNIX_HOST ? (archive.readUInt32LE(at + 38) >>> 16) & 0o777 : 0,
        offset: archive.readUInt32LE(at + 42),
    };
    if ([entry.packed, entry.size, entry.offset].includes(ZIP64)) throw new Error(`zip64 entry not supported: ${entry.name}`);
    return [entry, at + 46 + nameLength + archive.readUInt16LE(at + 30) + archive.readUInt16LE(at + 32)];
}

/** Every entry of the archive, in directory order. */
export function entries(archive) {
    const end = endOfDirectory(archive);
    const found = [];
    let at = archive.readUInt32LE(end + 16);
    if (at === ZIP64) throw new Error("zip64 archive not supported");
    for (let left = archive.readUInt16LE(end + 10); left > 0; left--) {
        const [entry, next] = entryAt(archive, at);
        found.push(entry);
        at = next;
    }
    return found;
}

/** The bytes an entry holds once unpacked. */
export function contents(archive, entry) {
    if (archive.readUInt32LE(entry.offset) !== LOCAL_ENTRY) throw new Error(`corrupt zip: no local entry for ${entry.name}`);
    const start = entry.offset + 30 + archive.readUInt16LE(entry.offset + 26) + archive.readUInt16LE(entry.offset + 28);
    const packed = archive.subarray(start, start + entry.packed);
    if (entry.method === STORED) return packed;
    if (entry.method === DEFLATED) return inflateRawSync(packed);
    throw new Error(`unsupported compression ${entry.method}: ${entry.name}`);
}

/** Where an entry lands under `root`; an entry that would leave it is refused. */
function destination(root, name) {
    const relative = normalize(name);
    if (isAbsolute(relative) || relative.split(sep).includes("..")) throw new Error(`entry escapes the archive: ${name}`);
    return join(root, relative);
}

/** Unpack every entry under `root`, keeping the POSIX mode an entry carries. */
export function extract(archive, root) {
    for (const entry of entries(archive)) {
        const target = destination(root, entry.name);
        if (entry.name.endsWith("/")) {
            mkdirSync(target, { recursive: true });
            continue;
        }
        mkdirSync(dirname(target), { recursive: true });
        writeFileSync(target, contents(archive, entry));
        if (entry.mode !== 0) chmodSync(target, entry.mode);
    }
}

function main() {
    const [command, path, root] = process.argv.slice(2);
    if (command === "list" && path) {
        process.stdout.write(entries(readFileSync(path)).map((entry) => `${entry.name}\n`).join(""));
    } else if (command === "extract" && path && root) {
        extract(readFileSync(path), root);
    } else {
        throw new Error("usage: unzip.mjs list <archive> | extract <archive> <dir>");
    }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) runMain(main);

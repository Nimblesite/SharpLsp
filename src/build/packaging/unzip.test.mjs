// Tests for [DIST-CI-SMOKE] and [DIST-CI-VSIX-SHARDS]: the one zip reader every
// build, CI and release step uses lists and unpacks an archive without `unzip`.
// Every archive here is written byte by byte, so the suite needs no zip tool.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { deflateRawSync } from "node:zlib";
import { contents, entries, extract } from "./unzip.mjs";

const TOOL = join(dirname(fileURLToPath(import.meta.url)), "unzip.mjs");
const UNIX = 3;
const DOS = 0;

/** A zip holding `files`: `{ name, data, deflate, mode, host }`, as a zip writer lays it out. */
function zip(files, comment = "") {
    const locals = [];
    const directory = [];
    let offset = 0;
    for (const { name, data = "", deflate = false, mode = 0o644, host = UNIX } of files) {
        const raw = Buffer.from(data);
        const packed = deflate ? deflateRawSync(raw) : raw;
        const local = Buffer.alloc(30);
        local.writeUInt32LE(0x04034b50, 0);
        local.writeUInt16LE(deflate ? 8 : 0, 8);
        local.writeUInt32LE(packed.length, 18);
        local.writeUInt32LE(raw.length, 22);
        local.writeUInt16LE(Buffer.byteLength(name), 26);
        local.writeUInt16LE(4, 28);
        const entry = Buffer.alloc(46);
        entry.writeUInt32LE(0x02014b50, 0);
        entry.writeUInt8(host, 5);
        entry.writeUInt16LE(deflate ? 8 : 0, 10);
        entry.writeUInt32LE(packed.length, 20);
        entry.writeUInt32LE(raw.length, 24);
        entry.writeUInt16LE(Buffer.byteLength(name), 28);
        entry.writeUInt16LE(2, 30);
        entry.writeUInt16LE(3, 32);
        entry.writeUInt32LE((mode << 16) >>> 0, 38);
        entry.writeUInt32LE(offset, 42);
        locals.push(local, Buffer.from(name), Buffer.alloc(4), packed);
        directory.push(entry, Buffer.from(name), Buffer.alloc(2), Buffer.from("why"));
        offset += 30 + Buffer.byteLength(name) + 4 + packed.length;
    }
    const end = Buffer.alloc(22);
    end.writeUInt32LE(0x06054b50, 0);
    end.writeUInt16LE(files.length, 8);
    end.writeUInt16LE(files.length, 10);
    end.writeUInt32LE(Buffer.concat(directory).length, 12);
    end.writeUInt32LE(offset, 16);
    end.writeUInt16LE(Buffer.byteLength(comment), 20);
    return Buffer.concat([...locals, ...directory, end, Buffer.from(comment)]);
}

/** A VSIX-shaped archive: a manifest, a deflated host binary, a stored sidecar, a folder. */
const HOST = "x".repeat(5000);
const VSIX = [
    { name: "extension/package.json", data: '{"name":"sharplsp"}', deflate: true },
    { name: "extension/bin/linux-x64/sharplsp", data: HOST, deflate: true, mode: 0o755 },
    { name: "extension/bin/all/sharplsp-sidecar-csharp", data: "sidecar", mode: 0o755 },
    { name: "extension/bin/all/empty.txt", data: "" },
    { name: "extension/media/", data: "" },
    { name: "extension/bin/win32-x64/sharplsp.exe", data: "MZ", host: DOS },
];

function scratch(run) {
    const dir = mkdtempSync(join(tmpdir(), "sharplsp-unzip-"));
    try {
        return run(dir);
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
}

test("entries are listed in directory order with their sizes, whatever follows the directory", () => {
    for (const comment of ["", "a release comment", "x".repeat(4000)]) {
        const listed = entries(zip(VSIX, comment));
        assert.deepEqual(
            listed.map((entry) => entry.name),
            VSIX.map((file) => file.name),
            `comment of ${comment.length} bytes`,
        );
        assert.equal(listed[1].size, 5000);
        assert.ok(listed[1].packed < 100, "a deflated entry is smaller than its content");
        assert.equal(listed[2].packed, listed[2].size, "a stored entry is its content");
        assert.equal(listed[1].mode, 0o755);
        assert.equal(listed[0].mode, 0o644);
        assert.equal(listed[5].mode, 0, "a DOS-written entry carries no POSIX mode");
    }
});

test("contents are the bytes that went in, deflated or stored, empty or large", () => {
    const archive = zip(VSIX);
    const byName = Object.fromEntries(entries(archive).map((entry) => [entry.name, entry]));
    for (const file of VSIX) {
        assert.equal(contents(archive, byName[file.name]).toString(), file.data, file.name);
    }
    const big = Buffer.alloc(3_000_000, "ab");
    const packed = zip([{ name: "big.bin", data: big, deflate: true }]);
    assert.ok(contents(packed, entries(packed)[0]).equals(big), "three megabytes round-trip");
    assert.ok(packed.length < big.length / 100, "and were really deflated");
});

test("extract writes every file and folder, and keeps the executable bit an entry carries", () => {
    scratch((dir) => {
        extract(zip(VSIX), dir);
        for (const file of VSIX.filter((entry) => !entry.name.endsWith("/"))) {
            assert.equal(readFileSync(join(dir, file.name), "utf8"), file.data, file.name);
        }
        assert.ok(statSync(join(dir, "extension/media")).isDirectory(), "an empty folder is made");
        assert.equal(statSync(join(dir, "extension/bin/all/empty.txt")).size, 0);
        if (process.platform !== "win32") {
            const mode = (name) => statSync(join(dir, name)).mode & 0o777;
            assert.equal(mode("extension/bin/linux-x64/sharplsp"), 0o755, "the host stays executable");
            assert.equal(mode("extension/bin/all/sharplsp-sidecar-csharp"), 0o755);
            assert.equal(mode("extension/package.json"), 0o644, "a manifest is not made executable");
        }
    });
});

test("an entry that would land outside the destination is refused and nothing escapes", () => {
    for (const name of ["../escaped.txt", "extension/../../escaped.txt", "/escaped.txt"]) {
        scratch((dir) => {
            const inside = join(dir, "inside");
            assert.throws(() => extract(zip([{ name, data: "x" }]), inside), /escapes the archive/u, name);
            assert.equal(existsSync(join(dir, "escaped.txt")), false, `${name} wrote nothing`);
        });
    }
});

test("what is not a readable zip is refused with its reason", () => {
    const good = zip(VSIX);
    assert.throws(() => entries(Buffer.from("plain text, not an archive at all")), /not a zip archive/u);
    assert.throws(() => entries(Buffer.alloc(0)), /not a zip archive/u);
    const noDirectory = Buffer.from(good);
    noDirectory.writeUInt32LE(0, entries(good).length > 0 ? good.readUInt32LE(good.length - 22 + 16) : 0);
    assert.throws(() => entries(noDirectory), /no directory entry/u);
    const zip64 = Buffer.from(good);
    zip64.writeUInt32LE(0xffffffff, good.length - 22 + 16);
    assert.throws(() => entries(zip64), /zip64 archive not supported/u);
    const odd = zip([{ name: "odd.bin", data: "x" }]);
    odd.writeUInt16LE(14, odd.length - 22 - 46 - 7 - 2 - 3 + 10);
    assert.throws(() => contents(odd, entries(odd)[0]), /unsupported compression 14: odd\.bin/u);
});

test("the command lists one entry a line, unpacks into a folder, and fails cleanly", () => {
    scratch((dir) => {
        const archive = join(dir, "sharplsp.vsix");
        writeFileSync(archive, zip(VSIX));
        const listed = spawnSync(process.execPath, [TOOL, "list", archive], { encoding: "utf8" });
        assert.equal(listed.status, 0, listed.stderr);
        assert.deepEqual(
            listed.stdout.trimEnd().split("\n"),
            VSIX.map((file) => file.name),
        );
        const out = join(dir, "out");
        const unpacked = spawnSync(process.execPath, [TOOL, "extract", archive, out], { encoding: "utf8" });
        assert.equal(unpacked.status, 0, unpacked.stderr);
        assert.equal(readFileSync(join(out, "extension/bin/linux-x64/sharplsp"), "utf8"), HOST);
        for (const args of [[], ["list"], ["extract", archive], ["explode", archive]]) {
            const refused = spawnSync(process.execPath, [TOOL, ...args], { encoding: "utf8" });
            assert.equal(refused.status, 1, `${args.join(" ")} is refused`);
            assert.match(refused.stderr, /^usage: unzip\.mjs list <archive> \| extract <archive> <dir>\n$/u);
            assert.equal(refused.stdout, "");
        }
        const missing = spawnSync(process.execPath, [TOOL, "list", join(dir, "absent.vsix")], { encoding: "utf8" });
        assert.equal(missing.status, 1);
        assert.match(missing.stderr, /ENOENT/u);
        assert.equal(missing.stderr.trimEnd().split("\n").length, 1, "one line, never a stack trace");
    });
});

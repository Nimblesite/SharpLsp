// The one pinned-download path: the netcoredbg fork ([DIST-DEBUGGER-BUNDLE]) and
// lspkit's release assets ([PROFILER-SHARED-LIBRARY]) both arrive through it.
// Bytes are hashed as received and unpacked only when the digest matches.
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { mkdirSync, rmSync } from 'node:fs';
import { join } from 'node:path';

const ATTEMPTS = 5;

/** A response worth asking for again: throttling (429) or a server-side failure (5xx and GitHub's 6xx). */
const transient = (status) => status === 429 || status >= 500;

/** The response at `url`, retried with backoff while GitHub answers with a transient status. */
async function download(label, url, attempt = 1) {
    const response = await fetch(url, { redirect: 'follow' });
    if (response.ok) return response;
    if (!transient(response.status) || attempt === ATTEMPTS) {
        throw new Error(`${label}: download failed with HTTP ${response.status} for ${url} after ${attempt} attempt(s)`);
    }
    process.stderr.write(`${label}: HTTP ${response.status} for ${url}, retrying (${attempt}/${ATTEMPTS})\n`);
    await new Promise((resolve) => setTimeout(resolve, 2_000 * 2 ** attempt));
    return download(label, url, attempt + 1);
}

/** The bytes at `url`, or an error unless they hash to `sha256`. */
export async function fetchPinned(label, url, sha256) {
    const response = await download(label, url);
    const bytes = Buffer.from(await response.arrayBuffer());
    const digest = createHash('sha256').update(bytes).digest('hex');
    if (digest === sha256) return bytes;
    throw new Error(
        `${label}: SHA-256 MISMATCH\n  expected ${sha256}\n  received ${digest}\n  from     ${url}\n` +
            'Refusing to unpack. Either the pin is stale or the artifact was tampered with.',
    );
}

// bsdtar reads every archive and detects the format itself; it is `tar` on macOS
// and System32's tar.exe on Windows, where Git Bash's GNU tar would otherwise win
// on PATH. The archive arrives on stdin and `cwd` is the destination, so every
// argument stays colon-free: GNU tar reads `C:\...` as host:path.
function tarCommand() {
    return process.platform === 'win32' ? join(process.env.SystemRoot ?? 'C:\\Windows', 'System32', 'tar.exe') : 'tar';
}

/** Replaces `destination` with the verified .tar.gz `bytes`, streamed to tar: GNU tar cannot sniff gzip on stdin. */
export function unpack(label, bytes, destination, tarArgs) {
    rmSync(destination, { recursive: true, force: true });
    mkdirSync(destination, { recursive: true });
    const result = spawnSync(tarCommand(), ['-xzf', '-', ...tarArgs], {
        input: bytes,
        stdio: ['pipe', 'inherit', 'inherit'],
        cwd: destination,
    });
    if (result.error) throw new Error(`${label}: tar: ${result.error.message}`);
    if (result.status !== 0) throw new Error(`${label}: tar exited ${result.status}`);
}

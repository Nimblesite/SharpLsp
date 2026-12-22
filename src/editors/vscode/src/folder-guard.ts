/**
 * Notices folders whose entries change when no filesystem event says so. On Linux, VS
 * Code never watches a folder made inside one it has only just seen, so what happens
 * there later goes unannounced; `files.watcherExclude` silences folders everywhere.
 *
 * Implements [VERIFY-UI-SOLUTION-EXPLORER], [VSCODE-REACTIVITY-WATCHERS].
 */
import * as fs from 'node:fs';
import * as vscode from 'vscode';

const GUARD_MS = 1000;

/** Each folder's last change; `undefined` once it is gone. */
type FolderTimes = Map<string, number | undefined>;

/**
 * Call `changed`, at most once a second, when an entry comes or goes in one of `folders`,
 * or a folder joins them. A folder on a share that never answers is asked once and holds
 * up no other.
 */
export function guardFolders(
  folders: () => ReadonlySet<string>,
  changed: () => void,
): vscode.Disposable {
  const known: FolderTimes = new Map();
  const asking = new Set<string>();
  const news = new Set<string>();
  const ask = async (folder: string): Promise<void> => {
    asking.add(folder);
    const time = await lastChange(folder);
    asking.delete(folder);
    if (known.has(folder) && known.get(folder) === time) return;
    known.set(folder, time);
    news.add(folder);
  };
  const timer = setInterval(() => {
    if (news.size > 0) changed();
    news.clear();
    const wanted = folders();
    for (const folder of known.keys()) if (!wanted.has(folder)) known.delete(folder);
    for (const folder of wanted) if (!asking.has(folder)) void ask(folder);
  }, GUARD_MS);
  return new vscode.Disposable(() => {
    clearInterval(timer);
  });
}

async function lastChange(folder: string): Promise<number | undefined> {
  try {
    return (await fs.promises.stat(folder)).mtimeMs;
  } catch {
    return undefined;
  }
}

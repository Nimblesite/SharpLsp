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

type FolderTimes = ReadonlyMap<string, number | undefined>;

/** Call `changed` when an entry comes or goes in one of `folders`, or the set itself changes. */
export function guardFolders(
  folders: () => ReadonlySet<string>,
  changed: () => void,
): vscode.Disposable {
  let stopped = false;
  let timer: NodeJS.Timeout | undefined;
  const check = async (known: FolderTimes): Promise<void> => {
    const now = await readTimes(folders());
    if (stopped) return;
    if (!sameTimes(known, now)) changed();
    checkLater(now);
  };
  const checkLater = (known: FolderTimes): void => {
    timer = setTimeout(() => {
      void check(known);
    }, GUARD_MS);
  };
  checkLater(new Map());
  return new vscode.Disposable(() => {
    stopped = true;
    clearTimeout(timer);
  });
}

async function readTimes(folders: ReadonlySet<string>): Promise<FolderTimes> {
  const read = async (folder: string): Promise<[string, number | undefined]> => {
    const time = await fs.promises.stat(folder).then(
      ({ mtimeMs }) => mtimeMs,
      () => undefined,
    );
    return [folder, time];
  };
  return new Map(await Promise.all([...folders].map(read)));
}

function sameTimes(left: FolderTimes, right: FolderTimes): boolean {
  return (
    left.size === right.size &&
    [...right].every(([folder, time]) => left.has(folder) && left.get(folder) === time)
  );
}

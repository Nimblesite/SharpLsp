// Projects, symbols and load progress for the progressive explorer suites
// ([PERF-PROGRESSIVE-LOAD]).
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { parseLoadProgressNotification } from '../../load-progress.js';
import type * as state from '../../state.js';

function makeRange(line: number): state.LspRange {
  return { start: { line, character: 0 }, end: { line: line + 1, character: 1 } };
}

export function makeProject(
  root: string,
  name: string,
  ext: '.fsproj' | '.csproj',
): { readonly project: state.ProjectNode; readonly sourcePath: string } {
  const dir = path.join(root, name);
  fs.mkdirSync(dir, { recursive: true });
  const projPath = path.join(dir, `${name}${ext}`);
  const srcName = ext === '.fsproj' ? 'Lib.fs' : 'Lib.cs';
  const sourcePath = path.join(dir, srcName);
  fs.writeFileSync(projPath, '<Project Sdk="Microsoft.NET.Sdk"></Project>\n');
  fs.writeFileSync(sourcePath, ext === '.fsproj' ? `module ${name}\n` : `namespace ${name};\n`);
  return { project: { name, path: projPath, symbols: [] }, sourcePath };
}

export function projectSymbolNode(
  proj: state.ProjectNode,
  sourcePath: string,
  symbolName: string,
): state.ProjectNode {
  return {
    name: proj.name,
    path: proj.path,
    symbols: [
      {
        file: sourcePath,
        symbols: [
          {
            name: symbolName,
            kind: 'Module',
            detail: null,
            access: 'public',
            range: makeRange(0),
            selectionRange: makeRange(0),
            children: [],
          },
        ],
      },
    ],
  };
}

export function progressEvent(
  solutionPath: string,
  language: 'fsharp' | 'csharp',
  phase: 'restoring' | 'loading' | 'loaded' | 'ready' | 'failed',
  project?: string,
  done = 1,
  total = 1,
): state.LoadProgressNotification {
  const parsed = parseLoadProgressNotification({
    solutionPath,
    language,
    phase,
    project,
    done,
    total,
  });
  assert.ok(parsed);
  return parsed;
}

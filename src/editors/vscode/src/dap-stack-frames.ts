// Pure frame helpers of `stackTrace` delivery: windowing, naming and the
// injected awaiting frames. Implements [DEBUG-FEATURES-STACK-ASYNC].
import { splitQualifiedName, withoutArguments, type RawFrame } from './dap-frames';
import { isRecord, type DapMessage } from './dap-emulate';

/** Narrow the parsed frames to the shape the transform reads. */
export function isFrameList(value: unknown): value is RawFrame[] {
  return Array.isArray(value);
}

/** Apply the caller's `startFrame`/`levels` window to enriched frames. */
export function withWindow(
  message: DapMessage,
  args: Record<string, unknown> | undefined,
): DapMessage {
  const body = isRecord(message.body) ? message.body : {};
  const frames = isFrameList(body.stackFrames) ? body.stackFrames : [];
  const start = Number(args?.startFrame ?? 0);
  const levels = Number(args?.levels ?? 0);
  if ((start <= 0 || !Number.isInteger(start)) && (levels <= 0 || !Number.isInteger(levels))) {
    return message;
  }
  const from = Number.isInteger(start) && start > 0 ? start : 0;
  const count = Number.isInteger(levels) && levels > 0 ? levels : frames.length;
  return { ...message, body: { ...body, stackFrames: frames.slice(from, from + count) } };
}

/** A frame's identity for dedup: its qualified name without arguments. */
export function nameKey(name: string): string {
  return withoutArguments(name);
}

/** The bare method a logical frame name renders. */
export function bareMethod(name: string): string {
  const segments = splitQualifiedName(nameKey(name));
  return segments[segments.length - 1] ?? name;
}

/** The index of the last enriched frame that was renamed from a machine. */
export function findLastRenamed(enriched: readonly RawFrame[], renamedKeys: Set<string>): number {
  for (let index = enriched.length - 1; index >= 0; index -= 1) {
    if (renamedKeys.has(nameKey(enriched[index]?.name ?? ''))) return index;
  }
  return enriched.length - 1;
}

/** Build one injected awaiting frame. */
export function syntheticFrame(
  id: number,
  name: string,
  source: { path: string; line: number } | undefined,
): RawFrame {
  if (source === undefined) return { id, name, line: 0, column: 0 };
  const segments = source.path.split(/[\\/]/);
  return {
    id,
    name,
    line: source.line,
    column: 1,
    source: { name: segments[segments.length - 1] ?? source.path, path: source.path },
  };
}

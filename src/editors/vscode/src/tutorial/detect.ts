// Implements [TUTORIAL-DETECT-LSP]: a step ticks only on SharpLsp's real, meaningful answer.
import { workspace, type CancellationToken } from 'vscode';
import type { MessageSignature, Middleware } from 'vscode-languageclient/node';
import * as log from '../log.js';
import { requestDocumentUri } from '../open-sync.js';
import { getErrorMessage, isRecord } from '../utils.js';
import type { TutorialStep } from './model.generated.js';
import { record } from './progress.js';
import { type ActionKind, actionOfMethod, languageOfId, stepOf } from './steps.js';
import type { App } from '../app.js';

/** The `sendRequest` middleware shape the client installs. */
export type SendRequest = NonNullable<Middleware['sendRequest']>;

/** Hover content that shows something: a non-empty string, value or list. */
function hasContent(contents: unknown): boolean {
  if (typeof contents === 'string') return contents.trim() !== '';
  if (Array.isArray(contents)) return contents.some(hasContent);
  return isRecord(contents) && hasContent(contents.value);
}

/** One location or a non-empty list of them. */
function hasLocations(result: unknown): boolean {
  return Array.isArray(result) ? result.length > 0 : isRecord(result);
}

function hasItems(result: unknown): boolean {
  if (Array.isArray(result)) return result.length > 0;
  return isRecord(result) && Array.isArray(result.items) && result.items.length > 0;
}

/** Whether `result` is an answer that shows the user something for `action`. */
export function isMeaningful(action: ActionKind, result: unknown): boolean {
  switch (action) {
    case 'Hover':
      return isRecord(result) && hasContent(result.contents);
    case 'Completion':
    case 'CodeAction':
      return hasItems(result);
    case 'Definition':
    case 'References':
      return hasLocations(result);
    case 'OpenFile':
    case 'SolutionExplorer':
      return false;
  }
}

/** LSP `CodeActionTriggerKind.Invoked`: the user asked (Cmd+., the lightbulb), not the editor. */
const INVOKED = 1;

/** Whether the user, not the editor, made the request: code actions also run automatically. */
export function isUserRequest(action: ActionKind, param: unknown): boolean {
  if (action !== 'CodeAction') return true;
  return isRecord(param) && isRecord(param.context) && param.context.triggerKind === INVOKED;
}

/** The step a response ticks, if any: a tracked method, a taught language, a meaningful answer. */
export function stepForResponse(
  method: string,
  languageId: string | undefined,
  result: unknown,
  param?: unknown,
): TutorialStep | undefined {
  const action = actionOfMethod(method);
  const language = languageId === undefined ? undefined : languageOfId(languageId);
  if (action === undefined || language === undefined) return undefined;
  const ticks = isUserRequest(action, param) && isMeaningful(action, result);
  return ticks ? stepOf(language, action) : undefined;
}

function languageIdOf(param: unknown): string | undefined {
  const uri = requestDocumentUri(param);
  return workspace.textDocuments.find((document) => document.uri.toString() === uri)?.languageId;
}

/** Record the step a response ticks. Never throws: the response is the user's, not ours. */
function note(app: App, type: string | MessageSignature, param: unknown, result: unknown): void {
  try {
    const method = typeof type === 'string' ? type : type.method;
    const step = stepForResponse(method, languageIdOf(param), result, param);
    if (step !== undefined) record(app, step);
  } catch (error: unknown) {
    log.warn(app, `Tutorial could not observe a response: ${getErrorMessage(error)}`);
  }
}

/** `inner` (or the bare request), observing each response and returning it unchanged. */
export function observeResponses(app: App, inner?: SendRequest): SendRequest {
  return async <P, R>(
    type: string | MessageSignature,
    param: P | undefined,
    token: CancellationToken | undefined,
    next: (type: string | MessageSignature, param?: P, token?: CancellationToken) => Promise<R>,
  ): Promise<R> => {
    const result = await (inner === undefined
      ? next(type, param, token)
      : inner(type, param, token, next));
    note(app, type, param, result);
    return result;
  };
}

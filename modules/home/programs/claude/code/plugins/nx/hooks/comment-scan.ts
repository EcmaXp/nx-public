import type { EngineInterface, Register } from 'claude-code'
import { passOn, runHook } from './hook-output'
import type { HookOutput } from './hook-output'
import { warmCore } from './wasm'

const SCANNER = 'nx-comment-scan'
const SCANNED_TOOLS = ['Write', 'Edit', 'MultiEdit', 'Bash'] as const
const NEW_PROCESS_SOURCES = ['startup', 'resume', 'fork'] as const

type Context = { additionalContext?: string[] }

export const withScanContext = <R extends Context>(beneath: R, scan: Pick<HookOutput, 'additionalContext'>): R =>
  scan.additionalContext
    ? { ...beneath, additionalContext: [...(beneath.additionalContext ?? []), scan.additionalContext] }
    : beneath

async function onPostToolUse<E, R extends Context>($: EngineInterface, e: E, next: (e: E) => Promise<R>) {
  const [scan, beneath] = await Promise.all([runHook($, SCANNER, { text: JSON.stringify(e) }), next(e)])
  if (scan.systemMessage) $.ui.log(scan.systemMessage)
  return withScanContext(beneath, scan)
}

function onSessionStart<E, R>($: EngineInterface, e: E, next: (e: E) => R) {
  warmCore($, SCANNER)
  return next(e)
}

export const register: Register = on => {
  on('classic.SessionStart', { source: NEW_PROCESS_SOURCES }, onSessionStart).catch(passOn)
  on('classic.PostToolUse', { tool_name: SCANNED_TOOLS }, onPostToolUse).catch(passOn)
}

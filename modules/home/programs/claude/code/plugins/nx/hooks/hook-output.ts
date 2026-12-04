import type { EngineInterface } from 'claude-code'
import { binaryOf } from './host'
import { askCore } from './wasm'
import type { CoreAnswer } from './wasm'

const HOOK_TIMEOUT_MS = 5_000
const HOOK_HEADER = { op: 'hook' }
const MAX_NEEDED_PATHS = 64

type Decision = { allow: true; reason?: string } | { deny: string } | Record<string, never>
type PermissionAnswer = { behavior: 'allow' }
type Exit = { exitCode: number; stdout: string; stderr: string }

export type HookOutput = {
  decision: Decision
  additionalContext?: string
  systemMessage?: string
  permissionRequest?: PermissionAnswer
}

export type PathFacts = Record<string, string | null>
export type GatherFacts = (paths: readonly string[]) => Promise<PathFacts>
export type AskCore = (header: Record<string, unknown>) => CoreAnswer | undefined
export type HookRun = {
  args?: readonly string[]
  header?: Record<string, unknown>
  text: string
  facts?: GatherFacts
}

const NO_OUTPUT: Exit = { exitCode: 1, stdout: '', stderr: '' }

const permissionAnswer = (specific: Record<string, any>): PermissionAnswer | undefined => {
  const isAllowed = specific.hookEventName === 'PermissionRequest' && specific.decision?.behavior === 'allow'
  return isAllowed ? { behavior: 'allow' } : undefined
}

const allowed = (reason: string): Decision => (reason ? { allow: true, reason } : { allow: true })

export const parseHookOutput = ({ exitCode, stdout, stderr }: Exit): HookOutput => {
  if (exitCode === 2) return { decision: { deny: stderr.trim() } }
  if (exitCode !== 0 || !stdout.trim()) return { decision: {} }
  let json: Record<string, any>
  try {
    json = JSON.parse(stdout)
  } catch {
    return { decision: {} }
  }
  const specific = json?.hookSpecificOutput ?? {}
  const reason = String(specific.permissionDecisionReason ?? '')
  const decision: Decision =
    specific.permissionDecision === 'deny'
      ? { deny: reason }
      : specific.permissionDecision === 'allow'
        ? allowed(reason)
        : {}
  return {
    decision,
    additionalContext: specific.additionalContext,
    systemMessage: json?.systemMessage,
    permissionRequest: permissionAnswer(specific),
  }
}

export async function runNative($: EngineInterface, name: string, args: readonly string[], text: string) {
  const bin = await binaryOf($, name)
  if (!bin) return parseHookOutput(NO_OUTPUT)
  return $.process
    .run([bin, ...args], { stdin: text, timeoutMs: HOOK_TIMEOUT_MS })
    .then(parseHookOutput, () => parseHookOutput(NO_OUTPUT))
}

const hasStdout = (answer: CoreAnswer | undefined): answer is CoreAnswer & { stdout: string } =>
  typeof answer?.stdout === 'string'

export const neededPaths = (answer: CoreAnswer | undefined): readonly string[] | undefined => {
  const paths: unknown = (answer?.need as { paths?: unknown } | null | undefined)?.paths
  if (!Array.isArray(paths)) return undefined
  const isWithinLimit = paths.length >= 1 && paths.length <= MAX_NEEDED_PATHS
  const isEveryPathAbsolute = paths.every(path => typeof path === 'string' && path.startsWith('/'))
  return isWithinLimit && isEveryPathAbsolute ? (paths as string[]) : undefined
}

async function gathered(facts: GatherFacts, paths: readonly string[]) {
  try {
    return await facts(paths)
  } catch {
    return undefined
  }
}

export async function askWithFacts(
  ask: AskCore,
  header: Record<string, unknown>,
  first: CoreAnswer | undefined,
  facts: GatherFacts,
) {
  const needed = hasStdout(first) ? undefined : neededPaths(first)
  const paths = needed && (await gathered(facts, needed))
  return paths ? ask({ ...header, paths }) : first
}

export async function runHook(
  $: EngineInterface,
  name: string,
  { args = [], header = HOOK_HEADER, text, facts }: HookRun,
) {
  const ask: AskCore = asked => askCore($, name, asked, text)
  const first = ask(header)
  const answer = facts ? await askWithFacts(ask, header, first, facts) : first
  if (hasStdout(answer)) return parseHookOutput({ exitCode: 0, stdout: answer.stdout, stderr: '' })
  return runNative($, name, args, text)
}

export function passOn<E, R>(_: EngineInterface, e: E, next: (e: E) => R) {
  return next(e)
}

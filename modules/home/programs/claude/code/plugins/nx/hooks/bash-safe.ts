import type { EngineInterface, FsEntry, Register } from 'claude-code'
import { parseHookOutput, passOn, runNative } from './hook-output'
import type { HookOutput } from './hook-output'
import { binaryOf, hostOf } from './host'
import { modeOf } from './modes'
import { askCore, coreGeneration, warmCore } from './wasm'
import type { CoreAnswer } from './wasm'

const SAFE = 'nx-bash-safe'
const HOOK_ARGS = ['hook'] as const
const SNAPSHOT_ARGS = ['snapshot'] as const
const SNAPSHOT_TIMEOUT_MS = 5_000
const RETRY_MS = 30_000
const SNAPSHOT_RUNS_PER_RELOAD = 2
const LOAD = { op: 'load' }
const HOOK = { op: 'hook' }
const WATCH_HOWS = ['realpath', 'list'] as const
const NEW_PROCESS_SOURCES = ['startup', 'resume', 'fork'] as const
const UNRESOLVED = 'unresolved'
const MISSING = 'missing'

type ToolCheck = { tool: string; input: unknown; agentId?: string }
type Verdict = {
  decision: 'allow' | 'ask' | 'deny'
  reason?: string
  rule?: string
  hook?: string
  setting?: string
  plugin?: string
}
type Prompt = { decision?: unknown; block?: string; preventContinuation?: true; stopReason?: string }
type Failure = { at: number; generation: number }
type Held = Snapshot & { fingerprint: string }

export type Watch = { path: string; how: (typeof WATCH_HOWS)[number] }
export type Snapshot = { text: string; rules: number; watch: Watch[] }
export type PolicyWorld = {
  generation(): number
  ask(header: Record<string, unknown>, text: string): CoreAnswer | undefined
  fingerprint(watch: readonly Watch[]): Promise<string>
  snapshot(): Promise<string | undefined>
}

const isWatch = (entry: any): entry is Watch =>
  typeof entry?.path === 'string' && entry.path.startsWith('/') && WATCH_HOWS.includes(entry.how)

export const parseSnapshot = (stdout = ''): Snapshot | undefined => {
  let document: any
  try {
    document = JSON.parse(stdout)
  } catch {
    return undefined
  }
  const watch: unknown = document?.watch
  const isLoadable = Number.isInteger(document?.rules) && Array.isArray(watch) && watch.every(isWatch)
  if (!isLoadable) return undefined
  return { text: stdout.trim(), rules: document.rules, watch: watch.map(({ path, how }) => ({ path, how })) }
}

export const isPlainAsk = ({ decision, rule, hook, setting, plugin }: Verdict) =>
  decision === 'ask' && rule === undefined && hook === undefined && setting === undefined && plugin === undefined

export const withLift = <R extends Verdict>(verdict: R, { decision }: Pick<HookOutput, 'decision'>) =>
  'allow' in decision ? { ...verdict, decision: 'allow' as const, reason: decision.reason } : verdict

export const withPromptAnswer = <R extends Prompt>(beneath: R, answer: Pick<HookOutput, 'permissionRequest'>) => {
  const { permissionRequest } = answer
  const isDecidedBeneath =
    beneath.decision !== undefined || beneath.block !== undefined || beneath.preventContinuation !== undefined
  const isAllowed = permissionRequest?.behavior === 'allow'
  return isAllowed && !isDecidedBeneath ? { ...beneath, decision: { behavior: 'allow' as const } } : beneath
}

export const checkPayload = (input: unknown, mode: string) => ({
  hook_event_name: 'PreToolUse',
  tool_name: 'Bash',
  tool_input: input,
  permission_mode: mode,
})

export function createPolicy(now: () => number) {
  let held: Held | undefined
  let loadedInto = 0
  let failure: Failure | undefined
  let isStale = false
  let reloading: Promise<void> | undefined
  let revalidating: Promise<void> | undefined

  const failed = (world: PolicyWorld) => {
    failure = { at: now(), generation: world.generation() }
  }

  const mayTry = (world: PolicyWorld) => {
    const isAnotherInstance = failure?.generation !== world.generation()
    return !failure || isAnotherInstance || now() - failure.at >= RETRY_MS
  }

  const load = (world: PolicyWorld) => {
    if (!held || !mayTry(world)) return false
    const generation = world.generation()
    const isLoaded = world.ask(LOAD, held.text)?.rules === held.rules
    loadedInto = isLoaded ? generation : 0
    failure = isLoaded ? undefined : { at: now(), generation }
    return isLoaded
  }

  const hold = (snapshot: Snapshot, fingerprint: string, world: PolicyWorld) => {
    held = { ...snapshot, fingerprint }
    isStale = false
    failure = undefined
    load(world)
  }

  const reload = async (world: PolicyWorld) => {
    let before = held && (await world.fingerprint(held.watch))
    for (let run = 0; run < SNAPSHOT_RUNS_PER_RELOAD; run += 1) {
      const snapshot = parseSnapshot(await world.snapshot())
      if (!snapshot) break
      const after = await world.fingerprint(snapshot.watch)
      const isUnchangedAcrossTheRun = before === after
      if (isUnchangedAcrossTheRun) return hold(snapshot, after, world)
      before = after
    }
    failed(world)
  }

  const reloadOnce = (world: PolicyWorld) => {
    if (reloading || !mayTry(world)) return
    reloading = reload(world)
      .catch(() => failed(world))
      .finally(() => {
        reloading = undefined
      })
  }

  const isUnchangedOnDisk = async (world: PolicyWorld, { watch, fingerprint }: Held) => {
    try {
      return (await world.fingerprint(watch)) === fingerprint
    } catch {
      return false
    }
  }

  const revalidation = async (world: PolicyWorld) => {
    const trusted = isStale ? undefined : held
    if (trusted && (await isUnchangedOnDisk(world, trusted))) return
    isStale = true
    reloadOnce(world)
  }

  const revalidate = (world: PolicyWorld) => {
    if (revalidating) return
    revalidating = revalidation(world)
      .catch(() => {})
      .finally(() => {
        revalidating = undefined
      })
  }

  const ask = (world: PolicyWorld, text: string) => {
    if (isStale) return undefined
    const isLoaded = loadedInto !== 0 && loadedInto === world.generation()
    return isLoaded || load(world) ? world.ask(HOOK, text) : undefined
  }

  const warm = (world: PolicyWorld) => {
    if (!held) reloadOnce(world)
  }

  const idle = async () => {
    while (revalidating || reloading) await (revalidating ?? reloading)
  }

  return { ask, warm, revalidate, idle }
}

function statOf($: EngineInterface, path: string) {
  return $.fs.stat(path, { resolve: true }).catch(() => undefined)
}

async function resolvedPathOf($: EngineInterface, path: string) {
  return (await statOf($, path))?.realPath ?? UNRESOLVED
}

async function entryOf($: EngineInterface, dir: string, { name, kind, size, mtimeMs, isLink }: FsEntry) {
  const behindLink = isLink ? await statOf($, `${dir}/${name}`) : undefined
  return [name, kind, size, mtimeMs, isLink, behindLink && [behindLink.realPath, behindLink.size, behindLink.mtimeMs]]
}

async function listingOf($: EngineInterface, path: string) {
  const stat = await statOf($, path)
  if (!stat) return MISSING
  if (stat.kind !== 'dir') return [stat.kind, stat.realPath, stat.size, stat.mtimeMs]
  const entries = await $.fs.list(path).catch(() => undefined)
  if (!entries) return MISSING
  const inNameOrder = [...entries].sort((a, b) => (a.name < b.name ? -1 : 1))
  return [stat.realPath, await Promise.all(inNameOrder.map(entry => entryOf($, path, entry)))]
}

function watchedOf($: EngineInterface, { path, how }: Watch) {
  return how === 'list' ? listingOf($, path) : resolvedPathOf($, path)
}

async function binaryPathOf($: EngineInterface) {
  const bin = await binaryOf($, SAFE)
  return bin ? resolvedPathOf($, bin) : MISSING
}

async function fingerprintOf($: EngineInterface, watch: readonly Watch[]) {
  const [binary, ...watched] = await Promise.all([binaryPathOf($), ...watch.map(entry => watchedOf($, entry))])
  return JSON.stringify([binary, watch, watched])
}

async function snapshotOf($: EngineInterface) {
  const [{ wasm }, bin] = await Promise.all([hostOf($), binaryOf($, SAFE)])
  if (!wasm || !bin) return undefined
  const ran = await $.process.run([bin, ...SNAPSHOT_ARGS], { timeoutMs: SNAPSHOT_TIMEOUT_MS })
  const isWholeSnapshot = ran.exitCode === 0 && !ran.isStdoutTruncated
  return isWholeSnapshot ? ran.stdout : undefined
}

function worldOf($: EngineInterface): PolicyWorld {
  return {
    generation: () => coreGeneration(SAFE),
    ask: (header, text) => askCore($, SAFE, header, text),
    fingerprint: watch => fingerprintOf($, watch),
    snapshot: () => snapshotOf($),
  }
}

const policy = createPolicy(Date.now)

async function answerOf($: EngineInterface, text: string) {
  const answer = policy.ask(worldOf($), text)
  if (typeof answer?.stdout === 'string') return parseHookOutput({ exitCode: 0, stdout: answer.stdout, stderr: '' })
  return runNative($, SAFE, HOOK_ARGS, text)
}

async function onCheck<E extends ToolCheck, R extends Verdict>($: EngineInterface, e: E, next: (e: E) => Promise<R>) {
  const verdict = await next(e)
  if (!isPlainAsk(verdict)) return verdict
  const answer = await answerOf($, JSON.stringify(checkPayload(e.input, modeOf(e.agentId))))
  policy.revalidate(worldOf($))
  return withLift(verdict, answer)
}

async function onPlanPrompt<E, R extends Prompt>($: EngineInterface, e: E, next: (e: E) => Promise<R>) {
  const [answer, beneath] = await Promise.all([answerOf($, JSON.stringify(e)), next(e)])
  policy.revalidate(worldOf($))
  return withPromptAnswer(beneath, answer)
}

function onSessionStart<E, R>($: EngineInterface, e: E, next: (e: E) => R) {
  warmCore($, SAFE)
  policy.warm(worldOf($))
  return next(e)
}

export const register: Register = on => {
  on('classic.SessionStart', { source: NEW_PROCESS_SOURCES }, onSessionStart).catch(passOn)
  on('tool.check', { tool: 'Bash' }, onCheck).catch(passOn)
  on('classic.PermissionRequest', { tool_name: 'Bash', permission_mode: 'plan' }, onPlanPrompt).catch(passOn)
}

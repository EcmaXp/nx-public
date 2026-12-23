import type { EngineInterface, Register } from 'claude-code'
import { passOn } from './hook-output'
import { anySocket, binaryOf, firstFile, hostOf } from './host'
import { seeMode } from './modes'

const DAEMON_RETRY_MS = 30_000
const TELEMETRY_RUN_MS = 2_000
const MAIN_LOOP = ''
const CODE_MODE_TOOLS = ['REPL', 'Poll'] as const

const TOOL_EVENTS = new Set(['PreToolUse', 'PostToolUse', 'PostToolUseFailure', 'PermissionRequest'])
const SIDEPULSE_EVENTS = new Set([
  'SessionStart',
  'SessionEnd',
  'UserPromptSubmit',
  'PreToolUse',
  'PostToolUse',
  'PostToolUseFailure',
  'PermissionRequest',
  'Notification',
  'PreCompact',
  'PostCompact',
  'Stop',
  'SubagentStop',
])
const VIBE_ISLAND_EVENTS = new Set([
  'SessionStart',
  'SessionEnd',
  'UserPromptSubmit',
  'PreToolUse',
  'PostToolUse',
  'Notification',
  'PreCompact',
  'Stop',
  'StopFailure',
  'SubagentStart',
  'SubagentStop',
])

export type Base = { session_id?: string; transcript_path?: string; cwd?: string; permission_mode?: string }
type Payload = Base & { hook_event_name: string; agent_id?: string }
type ToolCheck = { tool: string; input: unknown; tool_use_id?: string; agentId?: string }

let vibeIslandBridge: Promise<string | undefined> | undefined
let daemonDownUntil = 0
let sidepulseQueue: Promise<void> = Promise.resolve()
let vibeIslandQueue: Promise<void> = Promise.resolve()
const bases = new Map<string, Base>()

export const preToolUsePayload = (e: ToolCheck, base: Base) => ({
  ...base,
  hook_event_name: 'PreToolUse',
  tool_name: e.tool,
  tool_input: e.input,
  tool_use_id: e.tool_use_id,
  ...(e.agentId === undefined ? {} : { agent_id: e.agentId }),
})

export const bridgeRow = (row: object): object =>
  Object.fromEntries(Object.entries(row).filter(([key]) => key !== 'tool_response'))

function remember({ session_id, transcript_path, cwd, permission_mode, agent_id, hook_event_name }: Payload) {
  const loop = agent_id ?? MAIN_LOOP
  if (hook_event_name === 'SubagentStop') bases.delete(loop)
  else bases.set(loop, { session_id, transcript_path, cwd, permission_mode })
}

async function completeBase($: EngineInterface, base: Base): Promise<Base> {
  const isComplete = base.session_id !== undefined && base.cwd !== undefined && base.transcript_path !== undefined
  if (isComplete) return base
  const [session_id, cwd, info] = await Promise.all([
    base.session_id ?? $.session.id().catch(() => undefined),
    base.cwd ?? $.session.cwd().catch(() => undefined),
    base.transcript_path === undefined ? $.session.info().catch(() => undefined) : undefined,
  ])
  return { ...base, session_id, transcript_path: base.transcript_path ?? info?.transcriptPath, cwd }
}

async function sidepulse($: EngineInterface, event: string, body: string) {
  const { socket, sidepulseLog, forwarded } = await hostOf($)
  if (Date.now() >= daemonDownUntil) {
    const status = await $.http
      .fetch('http://hookd/sidepulse/claude', {
        method: 'POST',
        socketPath: socket,
        headers: { 'content-type': 'application/json', 'x-hook-env': JSON.stringify(forwarded) },
        body,
      })
      .then(
        r => r.status,
        () => undefined,
      )
    const isAnswered = status !== undefined && status < 500
    if (isAnswered) return
    daemonDownUntil = Date.now() + DAEMON_RETRY_MS
  }
  const isDroppedWithoutDaemon = TOOL_EVENTS.has(event)
  if (isDroppedWithoutDaemon) return
  const cli = await binaryOf($, 'sidepulse')
  if (cli)
    await $.process.run([cli, 'hook-log', '--provider', 'claude', '--log', sidepulseLog], {
      stdin: body,
      timeoutMs: TELEMETRY_RUN_MS,
    })
}

async function vibeIsland($: EngineInterface, body: string) {
  const { vibeIslandSockets } = await hostOf($)
  if (vibeIslandSockets.length && !(await anySocket($, vibeIslandSockets))) return
  const bridge = await (vibeIslandBridge ??= hostOf($).then(h => firstFile($, h.vibeIslandBridges)))
  if (bridge) await $.process.run([bridge, '--source', 'claude'], { stdin: body, timeoutMs: TELEMETRY_RUN_MS })
}

function reportInOrder($: EngineInterface, event: string, row: object | Promise<object>) {
  const body = Promise.resolve(row).then(payload => JSON.stringify(payload))
  if (SIDEPULSE_EVENTS.has(event))
    sidepulseQueue = sidepulseQueue.then(async () => sidepulse($, event, await body)).catch(() => {})
  if (VIBE_ISLAND_EVENTS.has(event)) {
    const bridgeBody = Promise.resolve(row).then(payload => JSON.stringify(bridgeRow(payload)))
    vibeIslandQueue = vibeIslandQueue.then(async () => vibeIsland($, await bridgeBody)).catch(() => {})
    bridgeBody.catch(() => {})
  }
  body.catch(() => {})
}

async function onClassic<E extends Payload, R>($: EngineInterface, e: E, next: (e: E) => Promise<R>) {
  remember(e)
  seeMode(e)
  reportInOrder($, e.hook_event_name, e)
  if (e.hook_event_name === 'SessionEnd') await Promise.all([sidepulseQueue, vibeIslandQueue])
  return next(e)
}

export function sessionFieldsOf($: EngineInterface, agentId?: string) {
  return completeBase($, bases.get(agentId ?? MAIN_LOOP) ?? bases.get(MAIN_LOOP) ?? {})
}

function onToolCheck<E extends ToolCheck, R>($: EngineInterface, e: E, next: (e: E) => R) {
  const isToolCall = e.tool_use_id !== undefined
  if (isToolCall) reportInOrder($, 'PreToolUse', sessionFieldsOf($, e.agentId).then(base => preToolUsePayload(e, base)))
  return next(e)
}

export const register: Register = on => {
  on('classic.SessionStart', onClassic).catch(passOn)
  on('classic.SessionEnd', onClassic).catch(passOn)
  on('classic.UserPromptSubmit', onClassic).catch(passOn)
  on('classic.Notification', onClassic).catch(passOn)
  on('classic.PreCompact', onClassic).catch(passOn)
  on('classic.PostCompact', onClassic).catch(passOn)
  on('classic.Stop', onClassic).catch(passOn)
  on('classic.StopFailure', onClassic).catch(passOn)
  on('classic.SubagentStart', onClassic).catch(passOn)
  on('classic.SubagentStop', onClassic).catch(passOn)
  on('classic.PostToolUse', onClassic).catch(passOn)
  on('classic.PostToolUse', { tool_name: CODE_MODE_TOOLS }, onClassic).catch(passOn)
  on('classic.PostToolUseFailure', onClassic).catch(passOn)
  on('classic.PostToolUseFailure', { tool_name: CODE_MODE_TOOLS }, onClassic).catch(passOn)
  on('classic.PermissionRequest', onClassic).catch(passOn)
  on('classic.PermissionRequest', { tool_name: CODE_MODE_TOOLS }, onClassic).catch(passOn)
  on('tool.check', onToolCheck).catch(passOn)
  on('tool.check', { tool: CODE_MODE_TOOLS }, onToolCheck).catch(passOn)
}

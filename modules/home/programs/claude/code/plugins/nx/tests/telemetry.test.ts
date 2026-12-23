import { expect, mock, test } from 'claude-code/testing'
import type { Engine } from 'claude-code/testing'
import type { EngineInterface, On } from 'claude-code'
import { parseEnv } from '../hooks/host'
import { bridgeRow, preToolUsePayload, sessionFieldsOf } from '../hooks/telemetry'

type World = { env?: string[]; isDaemonUp?: boolean; replies?: number[]; sessionIdAfter?: () => Promise<void> }

const SIDEPULSE = '/run/bin/sidepulse'
const BRIDGE = '/x/bridge'

const ran = (stdout: string) => ({
  exitCode: 0,
  stdout,
  stderr: '',
  isStdoutTruncated: false,
  isStderrTruncated: false,
})
const eventOf = (body: string) => JSON.parse(body).hook_event_name as string

const session = (on: On, { env = [], isDaemonUp = true, replies = [], sessionIdAfter }: World = {}) => {
  const seen = {
    posted: [] as string[],
    cli: [] as string[],
    bridged: [] as string[],
    runTimeouts: [] as (number | undefined)[],
    sessionReads: 0,
  }
  const queuedReplies = [...replies]
  on('process.run', (_, e) => {
    if (e.argv[0] === '/usr/bin/env') return { value: ran(['HOME=/Users/u', 'PATH=/run/bin', ...env].join('\n')) }
    if (e.argv[0] === SIDEPULSE) seen.cli.push(e.init?.stdin ?? '')
    if (e.argv[0] === BRIDGE) seen.bridged.push(e.init?.stdin ?? '')
    if (e.argv[0] === SIDEPULSE || e.argv[0] === BRIDGE) seen.runTimeouts.push(e.init?.timeoutMs)
    return { value: ran('') }
  })
  on('fs.stat', (_, e) =>
    e.path === SIDEPULSE || e.path === BRIDGE
      ? { value: { kind: 'file' as const, size: 1, mtimeMs: 0, isLink: false } }
      : { deny: 'no such file' },
  )
  on('http.fetch', (_, e) => {
    if (!isDaemonUp) return { deny: 'connection refused' }
    seen.posted.push(typeof e.init?.body === 'string' ? e.init.body : '')
    const status = queuedReplies.shift() ?? 200
    return { value: { status, ok: status >= 200 && status < 300, headers: {}, text: '' } }
  })
  on('session.id', async () => {
    seen.sessionReads += 1
    await sessionIdAfter?.()
    return { value: 'from-session' }
  })
  on('session.cwd', () => ({ value: '/from/session' }))
  on('session.info', () => ({ value: { transcriptPath: '/from/session.jsonl' } }))
  on('tool.call', () => ({ result: 'ran' }))
  on('tool.check', () => ({ decision: 'allow' as const }))
  on('classic.UserPromptSubmit', () => ({}))
  on('classic.SubagentStart', () => ({}))
  on('classic.PostToolUse', () => ({}))
  on('classic.PostToolUseFailure', () => ({}))
  on('classic.PermissionRequest', () => ({}))
  on('classic.SessionEnd', () => ({}))
  return seen
}

const LS_RESULT = { tool_name: 'Bash', tool_input: { command: 'ls' }, tool_response: {}, tool_use_id: 'u1' }
const PWD_RESULT = { tool_name: 'Bash', tool_input: { command: 'pwd' }, tool_response: {}, tool_use_id: 'u2' }

const flushed = ($: Engine) => $.classic.SessionEnd({ reason: 'other' })
const rowsOf = (bodies: string[], event: string) =>
  bodies.map(body => JSON.parse(body)).filter(row => row.hook_event_name === event)

test('env forwards only the keys sidepulse reads for origin and log path', () => {
  const host = parseEnv(
    ['HOME=/Users/u', 'SIDEPULSE_AGENT_ORIGIN=Claude Code CLI', 'TERM_PROGRAM=ghostty', 'VSCODE_PID=1', 'SECRET=x=y'].join(
      '\n',
    ),
  )
  expect(host.socket).toBe('/Users/u/.local/state/nx/hookd.sock')
  expect(host.sidepulseLog).toBe('/Users/u/.local/state/sidepulse/agent-monitor/claude.jsonl')
  expect(host.forwarded).toEqual({
    SIDEPULSE_AGENT_ORIGIN: 'Claude Code CLI',
    TERM_PROGRAM: 'ghostty',
    VSCODE_PID: '1',
  })
})

test('vibe island bridges are probed in the launcher order unless NX_VIBE_ISLAND_BIN pins one', () => {
  expect(parseEnv('HOME=/Users/u').vibeIslandBridges).toEqual([
    '/Applications/Vibe Island.app/Contents/Helpers/vibe-island-bridge',
    '/Applications/vibe-island.app/Contents/Helpers/vibe-island-bridge',
    '/Users/u/Applications/Vibe Island.app/Contents/Helpers/vibe-island-bridge',
    '/Users/u/.vibe-island/bin/vibe-island-bridge',
  ])
  expect(parseEnv('HOME=/Users/u\nNX_VIBE_ISLAND_BIN=/x/bridge').vibeIslandBridges).toEqual(['/x/bridge'])
})

test('the vibe island bridge waits for its socket unless NX_VIBE_ISLAND_BIN pins a bridge', () => {
  expect(parseEnv('HOME=/Users/u').vibeIslandSockets).toEqual(['/Users/u/.vibe-island/run/vibe-island.sock'])
  expect(parseEnv('HOME=/Users/u\nVIBE_ISLAND_SOCKET=/run/v.sock').vibeIslandSockets).toEqual([
    '/run/v.sock',
    '/Users/u/.vibe-island/run/vibe-island.sock',
  ])
  expect(parseEnv('HOME=/Users/u\nNX_VIBE_ISLAND_BIN=/x/bridge').vibeIslandSockets).toEqual([])
})

test('XDG_STATE_HOME moves the sidepulse log but not the daemon socket', () => {
  const host = parseEnv('HOME=/Users/u\nXDG_STATE_HOME=/s')
  expect(host.sidepulseLog).toBe('/s/sidepulse/agent-monitor/claude.jsonl')
  expect(host.socket).toBe('/Users/u/.local/state/nx/hookd.sock')
})

test('NX_HOOKD_SOCKET moves the daemon socket, as nx-hookd reads it', () => {
  expect(parseEnv('HOME=/Users/u\nNX_HOOKD_SOCKET=/run/h.sock').socket).toBe('/run/h.sock')
})

test('NX_HOOKS_WASM=0 turns wasm off, and nothing else does', () => {
  expect(parseEnv('HOME=/Users/u').wasm).toBe(true)
  expect(parseEnv('HOME=/Users/u\nNX_HOOKS_WASM=1').wasm).toBe(true)
  expect(parseEnv('HOME=/Users/u\nNX_HOOKS_WASM=').wasm).toBe(true)
  expect(parseEnv('HOME=/Users/u\nNX_HOOKS_WASM=0').wasm).toBe(false)
})

test('the host keeps HOME for a core to be told', () => {
  expect(parseEnv('HOME=/Users/u').home).toBe('/Users/u')
})

test('the PreToolUse row carries the tool input, the tool use id, and the subagent id', () => {
  const base = { session_id: 's', transcript_path: '/t', cwd: '/c', permission_mode: 'default' }
  const row = preToolUsePayload({ tool: 'Bash', input: { command: 'ls' }, tool_use_id: 'u1', agentId: 'a1' }, base)
  expect(row).toEqual({
    ...base,
    hook_event_name: 'PreToolUse',
    tool_name: 'Bash',
    tool_input: { command: 'ls' },
    tool_use_id: 'u1',
    agent_id: 'a1',
  })
  expect(Object.keys(row)).toEqual([
    'session_id',
    'transcript_path',
    'cwd',
    'permission_mode',
    'hook_event_name',
    'tool_name',
    'tool_input',
    'tool_use_id',
    'agent_id',
  ])
  const mainLoopRow = preToolUsePayload({ tool: 'Read', input: { file_path: '/f' }, tool_use_id: 'u2' }, base)
  expect(mainLoopRow).not.toHaveProperty('agent_id')
})

test('a tool call reports a PreToolUse row with the last classic session fields, and goes on', async ($, on) => {
  const seen = session(on)
  const prompt = { prompt: 'go', cwd: '/main', transcript_path: '/main.jsonl', permission_mode: 'plan' }
  await $.classic.UserPromptSubmit(prompt)
  expect(await $.tool.call({ tool: 'Bash', command: 'ls' })).toEqual({ result: 'ran' })
  await flushed($)
  expect(rowsOf(seen.posted, 'PreToolUse')).toEqual([
    {
      session_id: expect.any(String),
      transcript_path: '/main.jsonl',
      cwd: '/main',
      permission_mode: 'plan',
      hook_event_name: 'PreToolUse',
      tool_name: 'Bash',
      tool_input: { command: 'ls' },
      tool_use_id: expect.any(String),
    },
  ])
  expect(seen.sessionReads).toBe(0)
})

test('a subagent row carries the subagent id and the fields its own events gave', async ($, on) => {
  const seen = session(on)
  await $.classic.UserPromptSubmit({ prompt: 'go', cwd: '/main' })
  await $.classic.SubagentStart({ agent_id: 'a1', agent_type: 'general-purpose', cwd: '/worktree' })
  await $.tool.call({ tool: 'Bash', command: 'ls', agentId: 'a1' })
  await $.tool.call({ tool: 'Bash', command: 'pwd' })
  await $.tool.call({ tool: 'Bash', command: 'id', agentId: 'unseen' })
  await flushed($)
  expect(rowsOf(seen.posted, 'PreToolUse').map(row => [row.tool_input.command, row.cwd, row.agent_id])).toEqual([
    ['ls', '/worktree', 'a1'],
    ['pwd', '/main', undefined],
    ['id', '/main', 'unseen'],
  ])
})

test('before any classic event the row takes its session fields from the session', async ($, on) => {
  const seen = session(on)
  await $.tool.call({ tool: 'Read', file_path: '/f' })
  await flushed($)
  expect(rowsOf(seen.posted, 'PreToolUse')).toEqual([
    {
      session_id: 'from-session',
      transcript_path: '/from/session.jsonl',
      cwd: '/from/session',
      hook_event_name: 'PreToolUse',
      tool_name: 'Read',
      tool_input: { file_path: '/f' },
      tool_use_id: expect.any(String),
    },
  ])
})

test('a loop nothing was remembered for takes its session fields from the session', async () => {
  const $ = {
    session: {
      id: async () => 'from-session',
      cwd: async () => '/from/session',
      info: async () => ({ transcriptPath: '/from/session.jsonl' }),
    },
  } as unknown as EngineInterface
  expect(await sessionFieldsOf($, 'unseen')).toEqual({
    session_id: 'from-session',
    transcript_path: '/from/session.jsonl',
    cwd: '/from/session',
  })
})

test('rows keep their order while a PreToolUse row waits for its session fields', async ($, on) => {
  const clock = mock.clock(on)
  const seen = session(on, { sessionIdAfter: () => clock.sleep(100) })
  await $.tool.call({ tool: 'Read', file_path: '/f' })
  await $.classic.PostToolUse(LS_RESULT)
  expect(seen.posted).toEqual([])
  await clock.advance(100)
  await flushed($)
  expect(seen.posted.map(eventOf)).toEqual(['PreToolUse', 'PostToolUse', 'SessionEnd'])
})

test('PostToolUse, PostToolUseFailure and PermissionRequest report the payload a command hook reads', async ($, on) => {
  const seen = session(on)
  const call = { tool_name: 'Bash', tool_input: { command: 'ls' } }
  await $.classic.PostToolUse({ ...call, tool_response: { stdout: 'a' }, tool_use_id: 'u1', agent_id: 'a1' })
  await $.classic.PostToolUseFailure({ ...call, tool_use_id: 'u2', error: 'boom' })
  await $.classic.PermissionRequest(call)
  await flushed($)
  expect(seen.posted.map(eventOf)).toEqual(['PostToolUse', 'PostToolUseFailure', 'PermissionRequest', 'SessionEnd'])
  expect(JSON.parse(seen.posted[0] ?? '')).toEqual(
    expect.objectContaining({ ...call, tool_response: { stdout: 'a' }, tool_use_id: 'u1', agent_id: 'a1' }),
  )
})

test('a tool event is dropped, not sent through the CLI, while the daemon is down', async ($, on) => {
  const seen = session(on, { isDaemonUp: false })
  await $.tool.call({ tool: 'Bash', command: 'ls' })
  await $.classic.PostToolUse(LS_RESULT)
  await $.classic.PostToolUseFailure({ tool_name: 'Bash', tool_input: {}, tool_use_id: 'u2', error: 'boom' })
  await $.classic.PermissionRequest({ tool_name: 'Bash', tool_input: {} })
  await $.classic.UserPromptSubmit({ prompt: 'go' })
  await flushed($)
  expect(seen.cli.map(eventOf)).toEqual(['UserPromptSubmit', 'SessionEnd'])
})

test('a reply of 413 drops that row and the next tool event is still posted', async ($, on) => {
  const seen = session(on, { replies: [413] })
  await $.classic.PostToolUse(LS_RESULT)
  await $.classic.PostToolUse(PWD_RESULT)
  await flushed($)
  expect(rowsOf(seen.posted, 'PostToolUse').map(row => row.tool_use_id)).toEqual(['u1', 'u2'])
  expect(seen.cli).toEqual([])
})

test('a reply of 400 is not sent through the CLI', async ($, on) => {
  const seen = session(on, { replies: [400] })
  await $.classic.UserPromptSubmit({ prompt: 'go' })
  await flushed($)
  expect(seen.posted.map(eventOf)).toEqual(['UserPromptSubmit', 'SessionEnd'])
  expect(seen.cli).toEqual([])
})

test('a reply of 503 counts as a daemon that is down', async ($, on) => {
  const seen = session(on, { replies: [503] })
  await $.classic.PostToolUse(LS_RESULT)
  await $.classic.PostToolUse(PWD_RESULT)
  await $.classic.UserPromptSubmit({ prompt: 'go' })
  await flushed($)
  expect(rowsOf(seen.posted, 'PostToolUse').map(row => row.tool_use_id)).toEqual(['u1'])
  expect(seen.cli.map(eventOf)).toEqual(['UserPromptSubmit', 'SessionEnd'])
})

test('the CLI and the bridge get two seconds', async ($, on) => {
  const seen = session(on, { env: [`NX_VIBE_ISLAND_BIN=${BRIDGE}`], isDaemonUp: false })
  await $.classic.UserPromptSubmit({ prompt: 'go' })
  await flushed($)
  expect(seen.cli.map(eventOf)).toEqual(['UserPromptSubmit', 'SessionEnd'])
  expect(seen.bridged.map(eventOf)).toEqual(['UserPromptSubmit', 'SessionEnd'])
  expect(seen.runTimeouts).toEqual([2000, 2000, 2000, 2000])
})

test('a permission query without a tool use id is no tool call and reports no row', async ($, on) => {
  const seen = session(on)
  expect(await $.tool.check({ tool: 'Bash', input: { command: 'ls' } })).toEqual({ decision: 'allow' })
  await flushed($)
  expect(rowsOf(seen.posted, 'PreToolUse')).toEqual([])
})

test('the vibe island bridge hears PreToolUse and PostToolUse, the two the relay spawned it for', async ($, on) => {
  const seen = session(on, { env: [`NX_VIBE_ISLAND_BIN=${BRIDGE}`] })
  await $.tool.call({ tool: 'Bash', command: 'ls' })
  await $.classic.PostToolUse(LS_RESULT)
  await $.classic.PostToolUseFailure({ tool_name: 'Bash', tool_input: {}, tool_use_id: 'u2', error: 'boom' })
  await $.classic.PermissionRequest({ tool_name: 'Bash', tool_input: {} })
  await flushed($)
  expect(seen.bridged.map(eventOf)).toEqual(['PreToolUse', 'PostToolUse', 'SessionEnd'])
})

test('the vibe island bridge gets a row without the tool response', async ($, on) => {
  const seen = session(on, { env: [`NX_VIBE_ISLAND_BIN=${BRIDGE}`] })
  await $.classic.PostToolUse({ ...LS_RESULT, tool_response: { stdout: 'a' } })
  await flushed($)
  const [bridged] = rowsOf(seen.bridged, 'PostToolUse')
  expect(bridged).toEqual(expect.objectContaining({ tool_name: 'Bash', tool_use_id: 'u1' }))
  expect(bridged).not.toHaveProperty('tool_response')
  expect(rowsOf(seen.posted, 'PostToolUse')).toEqual([expect.objectContaining({ tool_response: { stdout: 'a' } })])
})

test('the bridge row keeps the tool input', () => {
  const row = {
    hook_event_name: 'PostToolUse',
    tool_name: 'Bash',
    tool_input: { command: 'x'.repeat(500) },
    tool_response: { stdout: 'a' },
    tool_use_id: 'u1',
  }
  expect(bridgeRow(row)).toEqual({
    hook_event_name: 'PostToolUse',
    tool_name: 'Bash',
    tool_input: { command: 'x'.repeat(500) },
    tool_use_id: 'u1',
  })
  expect(row.tool_response).toEqual({ stdout: 'a' })
})

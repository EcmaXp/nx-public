import { expect, mock, test } from 'claude-code/testing'
import type { Engine } from 'claude-code/testing'
import type { On } from 'claude-code'
import {
  checkPayload,
  createPolicy,
  isPlainAsk,
  parseSnapshot,
  withLift,
  withPromptAnswer,
} from '../hooks/bash-safe'
import type { PolicyWorld, Watch } from '../hooks/bash-safe'

const SAFE = 'nx-bash-safe'
const BIN = `/run/bin/${SAFE}`
const STORE_BIN = `/nix/store/abc-${SAFE}-0.1.0/bin/${SAFE}`
const NEXT_STORE_BIN = `/nix/store/def-${SAFE}-0.2.0/bin/${SAFE}`
const CORE_FILE = `/nix/store/abc-${SAFE}-0.1.0/share/${SAFE}/hook.v1.wasm`
const MANIFEST = '/Users/u/.nx/manifest/layers/bash-safe'
const LAYER = '/Users/u/nx/bash-safe'
const TMP = '/tmp/claude'
const RETRY_MS = 30_000
const MAX_ASKS = 2000
const ASKS_A_CORE_WOULD_HAVE_ANSWERED_WITHIN = 50
const MIB = 1024 * 1024
const SLOW_READ_MS = 1000
const SLOW_RUN_MS = 1000

const WATCH: Watch[] = [
  { path: MANIFEST, how: 'realpath' },
  { path: MANIFEST, how: 'list' },
  { path: LAYER, how: 'list' },
  { path: TMP, how: 'realpath' },
]

const allowLine = (reason: string) =>
  JSON.stringify({
    hookSpecificOutput: {
      hookEventName: 'PreToolUse',
      permissionDecision: 'allow',
      permissionDecisionReason: reason,
    },
  })
const PROMPT_ALLOW_LINE = JSON.stringify({
  hookSpecificOutput: { hookEventName: 'PermissionRequest', decision: { behavior: 'allow' } },
})
const BINARY_REASON = 'safe command: git status'
const CORE_REASON = 'safe command: from the core'

const PLAIN_ASK = { decision: 'ask' as const, reason: 'This command requires approval' }
const STATUS = { tool: 'Bash', input: { command: 'git status' } }

const snapshotOf = (note: string, rules = 2, watch: unknown = WATCH) =>
  JSON.stringify({ v: 1, source: 'manifest', files: [], problems: [], watch, facts: {}, rules, note })

test('a snapshot gives its own text, its rule count and its watch list', () => {
  const printed = `${snapshotOf('first')}\n`
  expect(parseSnapshot(printed)).toEqual({ text: snapshotOf('first'), rules: 2, watch: WATCH })
})

test('a snapshot that is not valid JSON, or carries no rule count or watch list, is not used', () => {
  expect(parseSnapshot(undefined)).toBe(undefined)
  expect(parseSnapshot('')).toBe(undefined)
  expect(parseSnapshot('unknown verb: snapshot')).toBe(undefined)
  expect(parseSnapshot('null')).toBe(undefined)
  expect(parseSnapshot(JSON.stringify({ watch: WATCH }))).toBe(undefined)
  expect(parseSnapshot(JSON.stringify({ rules: '2', watch: WATCH }))).toBe(undefined)
  expect(parseSnapshot(JSON.stringify({ rules: 2 }))).toBe(undefined)
})

test('a snapshot with a relative watch path is not used, since the path depends on a working directory', () => {
  expect(parseSnapshot(snapshotOf('first', 2, [{ path: 'policy', how: 'list' }]))).toBe(undefined)
})

test('a snapshot that asks for a comparison this module does not know is not used', () => {
  expect(parseSnapshot(snapshotOf('first', 2, [{ path: LAYER, how: 'checksum' }]))).toBe(undefined)
  expect(parseSnapshot(snapshotOf('first', 2, [LAYER]))).toBe(undefined)
})

test('only an ask that names no rule, hook, setting or plugin is a plain ask', () => {
  expect(isPlainAsk(PLAIN_ASK)).toBe(true)
  expect(isPlainAsk({ decision: 'ask' })).toBe(true)
  expect(isPlainAsk({ ...PLAIN_ASK, rule: 'Bash(git push:*)' })).toBe(false)
  expect(isPlainAsk({ ...PLAIN_ASK, hook: 'PreToolUse' })).toBe(false)
  expect(isPlainAsk({ ...PLAIN_ASK, setting: 'permissions.blockReadsOutsideWorkingDirectories' })).toBe(false)
  expect(isPlainAsk({ ...PLAIN_ASK, plugin: 'other' })).toBe(false)
  expect(isPlainAsk({ decision: 'allow' })).toBe(false)
  expect(isPlainAsk({ decision: 'deny', reason: 'no' })).toBe(false)
})

test('an allow lifts the verdict with the reason of the binary and keeps its other fields', () => {
  const verdict = { ...PLAIN_ASK, ceiling: 'ask' }
  expect(withLift(verdict, { decision: { allow: true, reason: BINARY_REASON } })).toEqual({
    decision: 'allow',
    reason: BINARY_REASON,
    ceiling: 'ask',
  })
})

test('this hook never denies and never asks: any other answer hands the verdict back as it is', () => {
  expect(withLift(PLAIN_ASK, { decision: {} })).toBe(PLAIN_ASK)
  expect(withLift(PLAIN_ASK, { decision: { deny: 'no' } })).toBe(PLAIN_ASK)
})

test('the payload is a PreToolUse of Bash with the whole input and the mode', () => {
  const input = { command: 'git status', dangerouslyDisableSandbox: true }
  expect(checkPayload(input, 'acceptEdits')).toEqual({
    hook_event_name: 'PreToolUse',
    tool_name: 'Bash',
    tool_input: input,
    permission_mode: 'acceptEdits',
  })
})

test('an allow answers an undecided prompt and keeps what else stood beneath', () => {
  const beneath = { stopReason: 'kept' }
  expect(withPromptAnswer(beneath, { permissionRequest: { behavior: 'allow' } })).toEqual({
    stopReason: 'kept',
    decision: { behavior: 'allow' },
  })
})

test('no answer leaves a prompt as it is', () => {
  const beneath = {}
  expect(withPromptAnswer(beneath, {})).toBe(beneath)
})

test('a decision, a block or a stop from beneath on the prompt stands', () => {
  const answer = { permissionRequest: { behavior: 'allow' as const } }
  const denied = { decision: { behavior: 'deny', message: 'no' } }
  const blocked = { block: 'held' }
  const stopped = { preventContinuation: true as const }
  expect(withPromptAnswer(denied, answer)).toBe(denied)
  expect(withPromptAnswer(blocked, answer)).toBe(blocked)
  expect(withPromptAnswer(stopped, answer)).toBe(stopped)
})

type Gate = { open: () => void; passed: Promise<void> }

const gate = (): Gate => {
  let open = () => {}
  const passed = new Promise<void>(resolve => {
    open = resolve
  })
  return { open, passed }
}

const fakeWorld = () => {
  const state = {
    now: 0,
    generation: 1,
    disk: 'first',
    printed: snapshotOf('first') as string | undefined,
    loadAnswer: undefined as Record<string, unknown> | undefined,
    isCoreSilent: false,
    isDiskReadable: true,
    isBinaryRunnable: true,
    snapshots: 0,
    fingerprints: 0,
    asked: [] as string[],
    loaded: undefined as { generation: number; note: string } | undefined,
    held: undefined as Gate | undefined,
    nextFingerprintHeld: undefined as Gate | undefined,
    whileSnapshotRuns: () => {},
  }
  const world: PolicyWorld = {
    generation: () => state.generation,
    ask: (header, text) => {
      const hasInstance = state.generation > 0 && !state.isCoreSilent
      if (!hasInstance) return undefined
      state.asked.push(`${header.op}@${state.generation}`)
      if (header.op === 'load') {
        const { rules, note } = JSON.parse(text)
        state.loaded = { generation: state.generation, note }
        return state.loadAnswer ?? { rules }
      }
      const isLoadedHere = state.loaded?.generation === state.generation
      return isLoadedHere ? { stdout: `${state.loaded?.note} decides ${text}` } : { native: true }
    },
    fingerprint: async watch => {
      state.fingerprints += 1
      const held = state.nextFingerprintHeld
      state.nextFingerprintHeld = undefined
      await held?.passed
      if (!state.isDiskReadable) throw new Error('unreadable')
      return JSON.stringify([watch, state.disk])
    },
    snapshot: async () => {
      state.snapshots += 1
      const printed = state.printed
      state.whileSnapshotRuns()
      await state.held?.passed
      if (!state.isBinaryRunnable) throw new Error('timed out')
      return printed
    },
  }
  const policy = createPolicy(() => state.now)
  const answer = () => policy.ask(world, 'ls')
  const revalidated = async () => {
    policy.revalidate(world)
    await policy.idle()
  }
  const rewritten = (note: string) => {
    state.disk = note
    state.printed = snapshotOf(note)
  }
  const snapshotRunStarted = () => {
    const started = gate()
    state.whileSnapshotRuns = started.open
    return started.passed
  }
  return { state, world, policy, answer, revalidated, rewritten, snapshotRunStarted }
}

const ready = async () => {
  const fake = fakeWorld()
  fake.policy.warm(fake.world)
  await fake.policy.idle()
  return fake
}

const FIRST_DECIDES = { stdout: 'first decides ls' }
const SECOND_DECIDES = { stdout: 'second decides ls' }

test('with nothing held the first call goes native, and its revalidation starts the load', async () => {
  const { state, answer, revalidated } = fakeWorld()
  expect(answer()).toBe(undefined)
  await revalidated()
  expect(answer()).toEqual(FIRST_DECIDES)
  expect(state.asked).toEqual(['load@1', 'hook@1'])
})

test('warming takes the snapshot and loads it before the first call', async () => {
  const { state, world, policy } = fakeWorld()
  policy.warm(world)
  await policy.idle()
  expect(state.asked).toEqual(['load@1'])
  policy.warm(world)
  await policy.idle()
  expect(state.snapshots).toBe(2)
})

test('the first load runs the snapshot twice, so its own watch list is read before the run too', async () => {
  const { state } = await ready()
  expect(state.snapshots).toBe(2)
  expect(state.asked).toEqual(['load@1'])
})

test('an answer reads no fingerprint', async () => {
  const { state, answer } = await ready()
  const readsBefore = state.fingerprints
  expect(answer()).toEqual(FIRST_DECIDES)
  expect(answer()).toEqual(FIRST_DECIDES)
  expect(state.fingerprints).toBe(readsBefore)
})

test('the core answers while the fingerprint of a revalidation is still being read', async () => {
  const { state, world, policy, answer } = await ready()
  const slowRead = gate()
  state.nextFingerprintHeld = slowRead
  policy.revalidate(world)
  expect(answer()).toEqual(FIRST_DECIDES)
  slowRead.open()
  await policy.idle()
  expect(answer()).toEqual(FIRST_DECIDES)
})

test('two answers during one running revalidation read the fingerprint once', async () => {
  const { state, world, policy, answer } = await ready()
  const readsBefore = state.fingerprints
  const slowRead = gate()
  state.nextFingerprintHeld = slowRead
  expect(answer()).toEqual(FIRST_DECIDES)
  policy.revalidate(world)
  expect(answer()).toEqual(FIRST_DECIDES)
  policy.revalidate(world)
  slowRead.open()
  await policy.idle()
  expect(state.fingerprints).toBe(readsBefore + 1)
  expect(state.snapshots).toBe(2)
})

test('a revalidation that finds nothing changed starts no reload, and the next one reads again', async () => {
  const { state, answer, revalidated } = await ready()
  const readsBefore = state.fingerprints
  await revalidated()
  await revalidated()
  expect(state.fingerprints).toBe(readsBefore + 2)
  expect(state.snapshots).toBe(2)
  expect(answer()).toEqual(FIRST_DECIDES)
})

test('the call that finds a change is still answered from the held policy', async () => {
  const { state, answer, revalidated, rewritten } = await ready()
  rewritten('second')
  expect(answer()).toEqual(FIRST_DECIDES)
  expect(state.snapshots).toBe(2)
  await revalidated()
  expect(answer()).toEqual(SECOND_DECIDES)
  expect(state.snapshots).toBe(3)
})

test('after a revalidation found a change every call goes native until the new snapshot is loaded', async () => {
  const { state, world, policy, answer, rewritten, snapshotRunStarted } = await ready()
  rewritten('second')
  state.held = gate()
  const reloadRuns = snapshotRunStarted()
  expect(answer()).toEqual(FIRST_DECIDES)
  policy.revalidate(world)
  await reloadRuns
  expect(answer()).toBe(undefined)
  expect(answer()).toBe(undefined)
  expect(state.asked).toEqual(['load@1', 'hook@1'])
  state.held.open()
  await policy.idle()
  expect(answer()).toEqual(SECOND_DECIDES)
  expect(state.snapshots).toBe(3)
})

test('two revalidations during a reload start one snapshot', async () => {
  const { state, world, policy, answer, rewritten, snapshotRunStarted } = await ready()
  rewritten('second')
  state.held = gate()
  const reloadRuns = snapshotRunStarted()
  policy.revalidate(world)
  await reloadRuns
  policy.revalidate(world)
  policy.revalidate(world)
  expect(state.snapshots).toBe(3)
  state.held.open()
  await policy.idle()
  expect(state.snapshots).toBe(3)
  expect(answer()).toEqual(SECOND_DECIDES)
})

test('a stale policy is not compared again: its revalidation only asks for the reload', async () => {
  const { state, world, policy, answer, rewritten, snapshotRunStarted } = await ready()
  rewritten('second')
  state.held = gate()
  const reloadRuns = snapshotRunStarted()
  policy.revalidate(world)
  await reloadRuns
  const readsBefore = state.fingerprints
  policy.revalidate(world)
  expect(state.fingerprints).toBe(readsBefore)
  state.held.open()
  await policy.idle()
  expect(answer()).toEqual(SECOND_DECIDES)
})

test('a stale policy stays native after a failed reload and comes back after a later good one', async () => {
  const { state, answer, revalidated, rewritten } = await ready()
  rewritten('second')
  state.printed = undefined
  await revalidated()
  expect(answer()).toBe(undefined)
  expect(state.snapshots).toBe(3)
  await revalidated()
  expect(answer()).toBe(undefined)
  expect(state.snapshots).toBe(3)
  state.printed = snapshotOf('second')
  state.now += RETRY_MS
  await revalidated()
  expect(answer()).toEqual(SECOND_DECIDES)
  expect(state.snapshots).toBe(4)
})

test('a policy changed back to the held text stays native until a reload held a snapshot again', async () => {
  const { state, answer, revalidated, rewritten } = await ready()
  rewritten('second')
  state.printed = undefined
  await revalidated()
  rewritten('first')
  state.printed = undefined
  await revalidated()
  expect(answer()).toBe(undefined)
  state.printed = snapshotOf('first')
  state.now += RETRY_MS
  await revalidated()
  expect(answer()).toEqual(FIRST_DECIDES)
})

test('a watch list that cannot be read marks the policy stale, and the revalidation rejects nothing', async () => {
  const { state, world, policy, answer } = await ready()
  state.isDiskReadable = false
  expect(policy.revalidate(world)).toBe(undefined)
  await policy.idle()
  expect(answer()).toBe(undefined)
  expect(state.snapshots).toBe(2)
})

test('a revalidation that throws does not throw into its caller and leaves the policy native', async () => {
  const { world, policy, answer } = await ready()
  const throwing: PolicyWorld = {
    ...world,
    fingerprint: () => {
      throw new Error('no file system')
    },
  }
  expect(policy.revalidate(throwing)).toBe(undefined)
  await policy.idle()
  expect(answer()).toBe(undefined)
})

test('a revalidation whose reload cannot even start throws nothing into its caller', async () => {
  const { state, world, policy, answer, rewritten } = await ready()
  const withoutCore: PolicyWorld = {
    ...world,
    generation: () => {
      throw new Error('no core')
    },
  }
  rewritten('second')
  expect(policy.revalidate(withoutCore)).toBe(undefined)
  await policy.idle()
  expect(answer()).toBe(undefined)
  expect(state.snapshots).toBe(2)
  const nothingHeld = fakeWorld()
  expect(nothingHeld.policy.revalidate(withoutCore)).toBe(undefined)
  await nothingHeld.policy.idle()
})

test('a rule count that differs from the snapshot keeps the hook on the native path', async () => {
  const { state, answer, revalidated } = fakeWorld()
  state.loadAnswer = { rules: 3 }
  await revalidated()
  expect(answer()).toBe(undefined)
  expect(state.asked).toEqual(['load@1'])
})

test('a load the core cannot take, or answers with a native marker, keeps the hook on the native path', async () => {
  for (const refusal of [{ loadAnswer: { native: true } }, { isCoreSilent: true }]) {
    const { state, answer, revalidated } = fakeWorld()
    Object.assign(state, refusal)
    await revalidated()
    expect(answer()).toBe(undefined)
    expect(state.snapshots).toBe(2)
    expect(state.asked.filter(op => op.startsWith('hook'))).toEqual([])
  }
})

test('a load that failed is tried again only after 30 seconds', async () => {
  const { state, answer, revalidated } = fakeWorld()
  state.loadAnswer = { rules: 3 }
  await revalidated()
  state.loadAnswer = undefined
  state.now += RETRY_MS - 1
  expect(answer()).toBe(undefined)
  expect(state.asked).toEqual(['load@1'])
  state.now += 1
  expect(answer()).toEqual(FIRST_DECIDES)
  expect(state.asked).toEqual(['load@1', 'load@1', 'hook@1'])
  expect(state.snapshots).toBe(2)
})

test('a replaced core instance is loaded with the held snapshot before it is asked for a decision', async () => {
  const { state, answer } = await ready()
  expect(answer()).toEqual(FIRST_DECIDES)
  state.generation = 2
  expect(answer()).toEqual(FIRST_DECIDES)
  expect(state.asked).toEqual(['load@1', 'hook@1', 'load@2', 'hook@2'])
  expect(state.snapshots).toBe(2)
})

test('a replaced core instance that refuses the load is not asked for a decision', async () => {
  const { state, answer } = await ready()
  state.generation = 2
  state.loadAnswer = { native: true }
  expect(answer()).toBe(undefined)
  expect(state.asked).toEqual(['load@1', 'load@2'])
})

test('a core that arrives after the snapshot is loaded at the first call, with no wait', async () => {
  const { state, answer, revalidated } = fakeWorld()
  state.generation = 0
  await revalidated()
  expect(answer()).toBe(undefined)
  state.generation = 1
  expect(answer()).toEqual(FIRST_DECIDES)
  expect(state.snapshots).toBe(2)
})

test('a binary that does not know the snapshot verb is asked for one again only after 30 seconds', async () => {
  const { state, answer, revalidated } = fakeWorld()
  state.printed = undefined
  await revalidated()
  expect(state.snapshots).toBe(1)
  state.now += RETRY_MS - 1
  await revalidated()
  expect(state.snapshots).toBe(1)
  state.now += 1
  await revalidated()
  expect(state.snapshots).toBe(2)
  expect(answer()).toBe(undefined)
  expect(state.asked).toEqual([])
})

test('a new core instance lifts the 30 seconds, as it comes with a new binary', async () => {
  const { state, answer, revalidated } = fakeWorld()
  state.printed = undefined
  await revalidated()
  state.generation = 2
  state.printed = snapshotOf('first')
  await revalidated()
  expect(state.snapshots).toBe(3)
  expect(answer()).toEqual(FIRST_DECIDES)
})

test('a snapshot run that fails or outlasts its time leaves the hook on the native path for 30 seconds', async () => {
  const { state, answer, revalidated } = fakeWorld()
  state.isBinaryRunnable = false
  await revalidated()
  await revalidated()
  expect(state.snapshots).toBe(1)
  expect(answer()).toBe(undefined)
  state.isBinaryRunnable = true
  state.now += RETRY_MS
  await revalidated()
  expect(answer()).toEqual(FIRST_DECIDES)
})

test('a policy that changes while the snapshot runs is read again, and the later text is loaded', async () => {
  const { state, answer, revalidated, rewritten } = await ready()
  rewritten('second')
  state.whileSnapshotRuns = () => {
    state.whileSnapshotRuns = () => {}
    rewritten('third')
  }
  await revalidated()
  expect(state.snapshots).toBe(4)
  expect(answer()).toEqual({ stdout: 'third decides ls' })
})

test('a policy that changes during every snapshot run is not loaded, and is read again after 30 seconds', async () => {
  const { state, answer, revalidated } = await ready()
  state.whileSnapshotRuns = () => {
    state.disk = `run ${state.snapshots}`
  }
  state.disk = 'second'
  await revalidated()
  expect(state.snapshots).toBe(4)
  await revalidated()
  expect(state.snapshots).toBe(4)
  expect(state.asked).toEqual(['load@1'])
  state.now += RETRY_MS
  await revalidated()
  expect(state.snapshots).toBe(6)
  expect(answer()).toBe(undefined)
})

const uleb = (n: number): number[] => (n < 128 ? [n] : [(n & 127) | 128, ...uleb(n >>> 7)])
const sleb = (n: number): number[] => (n < 64 ? [n] : [(n & 127) | 128, ...sleb(n >>> 7)])
const bytesOf = (text: string) => [...new TextEncoder().encode(text)]
const vec = (items: number[][]) => [...uleb(items.length), ...items.flat()]
const named = (text: string) => vec(bytesOf(text).map(b => [b]))
const section = (id: number, body: number[]) => [id, ...uleb(body.length), ...body]
const signature = (params: number[], results: number[]) => [
  0x60,
  ...vec(params.map(p => [p])),
  ...vec(results.map(r => [r])),
]
const body = (code: number[]) => vec([0, ...code, 0x0b].map(b => [b]))
const exported = (name: string, kind: number, index: number) => [...named(name), kind, index]

const I32 = 0x7f
const I64 = 0x7e
const ANSWER_AT = 16
const REQUEST_AT = 4096
const WORD_BYTES = 4

const blockAt = (at: number, length: number) => [0x42, ...sleb(at), 0x42, 32, 0x86, 0x42, ...sleb(length), 0x84]
const wordOf = (text: string) => bytesOf(text).reduceRight((word, byte) => word * 256 + byte, 0)
const wordStarts = (length: number) => {
  const whole = Array.from({ length: Math.floor(length / WORD_BYTES) }, (_, i) => i * WORD_BYTES)
  return length % WORD_BYTES ? [...whole, length - WORD_BYTES] : whole
}
const requestStartsWith = (prefix: string) =>
  wordStarts(prefix.length).flatMap(at => [
    ...[0x20, 0x00, 0x28, 0x00, ...uleb(at)],
    ...[0x41, ...sleb(wordOf(prefix.slice(at, at + WORD_BYTES))), 0x46],
    ...(at ? [0x71] : []),
  ])

type Case = readonly [requestStart: string, answer: string]

const coreModule = (cases: readonly Case[], otherwise: string) => {
  const answers = [...cases.map(([, answer]) => answer), otherwise]
  const starts = answers.map((_, i) => ANSWER_AT + bytesOf(answers.slice(0, i).join('')).length)
  const blocks = answers.map((answer, i) => blockAt(starts[i] ?? 0, bytesOf(answer).length))
  const answerOtherwise = blocks[cases.length] ?? []
  const call = cases.reduceRight(
    (rest, [start], i) => [...requestStartsWith(start), 0x04, I64, ...(blocks[i] ?? []), 0x05, ...rest, 0x0b],
    answerOtherwise,
  )
  const data = bytesOf(answers.join(''))
  return new Uint8Array([
    ...[0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00],
    ...section(1, vec([signature([I32], [I32]), signature([I32, I32], []), signature([I32, I32], [I64])])),
    ...section(3, vec([[0], [1], [2]])),
    ...section(5, vec([[0x00, 1]])),
    ...section(
      7,
      vec([
        exported('memory', 0x02, 0),
        exported('nx_alloc', 0x00, 0),
        exported('nx_free', 0x00, 1),
        exported('nx_call', 0x00, 2),
      ]),
    ),
    ...section(10, vec([body([0x41, ...sleb(REQUEST_AT)]), body([]), body(call)])),
    ...section(11, vec([[0x00, 0x41, ...sleb(ANSWER_AT), 0x0b, ...vec(data.map(b => [b]))]])),
  ])
}

const LOAD_START = '{"op":"load"}\n'
const HOOK_START = '{"op":"hook"}\n'
const coreCounting = (rules: number) =>
  coreModule(
    [
      [LOAD_START, JSON.stringify({ rules })],
      [HOOK_START, JSON.stringify({ stdout: allowLine(CORE_REASON) })],
    ],
    JSON.stringify({ native: true }),
  )

type Verdict = {
  decision: 'allow' | 'ask' | 'deny'
  reason?: string
  rule?: string
  hook?: string
  setting?: string
  plugin?: string
}
type Run = { argv: readonly string[]; stdin: string }
type Session = {
  beneath?: Verdict
  native?: string
  snapshot?: string
  core?: Uint8Array
  prompt?: object
  env?: string[]
  isEnvReadable?: boolean
}

const ran = (stdout: string, exitCode = 0) => ({
  exitCode,
  stdout,
  stderr: '',
  isStdoutTruncated: false,
  isStderrTruncated: false,
})
const found = (kind: 'file' | 'dir', realPath: string | undefined, size = 0, mtimeMs = 0, isLink = false) => ({
  kind,
  size,
  mtimeMs,
  isLink,
  realPath,
})
const base64Of = (bytes: Uint8Array) => (bytes as unknown as { toBase64(): string }).toBase64()

const session = (on: On, world: Session = {}) => {
  const { beneath = PLAIN_ASK, native = allowLine(BINARY_REASON), snapshot, core, prompt = {} } = world
  const { env = [], isEnvReadable = true } = world
  const printedEnv = ['HOME=/Users/u', 'PATH=/run/bin', ...env].join('\n')
  const seen = { hooks: [] as Run[], snapshots: 0, fingerprints: 0, beneathAsked: 0, promptsBeneath: 0, toolsRun: 0 }
  const engine = { verdict: beneath as Verdict }
  const disk = {
    binary: STORE_BIN,
    manifest: '/nix/store/m1-layers/bash-safe',
    tmp: '/private/tmp/claude' as string | undefined,
    layer: [
      { name: 'git.toml', kind: 'file' as const, size: 120, mtimeMs: 1, isLink: false },
      { name: 'linked.toml', kind: 'other' as const, size: 0, mtimeMs: 0, isLink: true },
    ],
    linkedMtimeMs: 1,
    watchReadMs: 0,
    snapshotRunMs: 0,
  }
  const clock = mock.clock(on)
  on('process.run', async (_, e) => {
    const [bin, verb] = e.argv
    if (bin === '/usr/bin/env') return isEnvReadable ? { value: ran(printedEnv) } : { deny: 'no env' }
    if (bin !== BIN) return { value: ran('') }
    if (verb === 'snapshot') {
      seen.snapshots += 1
      if (disk.snapshotRunMs) await clock.sleep(disk.snapshotRunMs)
      return { value: snapshot === undefined ? ran('', 2) : ran(`${snapshot}\n`) }
    }
    seen.hooks.push({ argv: e.argv, stdin: e.init?.stdin ?? '' })
    return { value: ran(native) }
  })
  on('fs.stat', async (_, e) => {
    const resolved = (realPath: string | undefined) => (e.resolve ? realPath : undefined)
    const isOncePerFingerprint = e.path === TMP
    if (isOncePerFingerprint) seen.fingerprints += 1
    if (e.resolve && disk.watchReadMs) await clock.sleep(disk.watchReadMs)
    if (e.path === BIN) return { value: found('file', resolved(disk.binary), 1) }
    if (e.path === CORE_FILE && core) return { value: found('file', undefined, core.length) }
    if (e.path === MANIFEST) return { value: found('file', resolved(disk.manifest), 40, 1, true) }
    if (e.path === LAYER) return { value: found('dir', resolved(LAYER)) }
    if (e.path === `${LAYER}/linked.toml`)
      return { value: found('file', resolved('/Users/u/shared/linked.toml'), 80, disk.linkedMtimeMs, true) }
    if (e.path === TMP && disk.tmp) return { value: found('dir', resolved(disk.tmp)) }
    return { deny: 'no such file' }
  })
  on('fs.list', (_, e) => (e.path === LAYER ? { value: disk.layer } : { deny: 'no such directory' }))
  on('fs.read', (_, e) => {
    const offset = e.offset ?? 0
    return { value: { base64: base64Of((core ?? new Uint8Array()).subarray(offset, offset + (e.length ?? 0))) } }
  })
  on('wasm.compile', (_, e) => ({ value: { base64: e.base64 } }))
  on('http.fetch', () => ({ value: { status: 200, ok: true, headers: {}, text: '' } }))
  on('session.id', () => ({ value: 'from-session' }))
  on('session.cwd', () => ({ value: '/from/session' }))
  on('session.info', () => ({ value: { transcriptPath: '/from/session.jsonl' } }))
  on('classic.SessionStart', () => ({}))
  on('classic.UserPromptSubmit', () => ({}))
  on('classic.SubagentStart', () => ({}))
  on('classic.PostToolUse', () => ({}))
  on('classic.PermissionRequest', () => {
    seen.promptsBeneath += 1
    return prompt
  })
  on('tool.call', () => {
    seen.toolsRun += 1
    return { result: 'ran' }
  })
  on('tool.check', () => {
    seen.beneathAsked += 1
    return engine.verdict
  })
  return { seen, disk, engine, clock }
}

type Live = ReturnType<typeof session>

const check = ($: Engine) => $.tool.check(STATUS)
const payloadsOf = (hooks: Run[]) => hooks.map(run => JSON.parse(run.stdin))
const modesOf = (hooks: Run[]) => payloadsOf(hooks).map(payload => payload.permission_mode)
const liftedBy = (reason: string) => ({ decision: 'allow', reason })

const answeredByCore = async <R>({ seen, clock }: Live, ask: () => Promise<R>) => {
  for (let asks = 0; asks < MAX_ASKS; asks += 1) {
    const before = seen.hooks.length
    const answer = await ask()
    const isAnsweredByCore = seen.hooks.length === before
    if (isAnsweredByCore) return answer
    await clock.settle()
  }
  throw new Error('the core never answered')
}

const eventually = async ({ clock }: Live, isDone: () => boolean) => {
  for (let waits = 0; waits < MAX_ASKS && !isDone(); waits += 1) await clock.settle()
}

const answeredWhileReadsSleep = async <R>(live: Live, ask: () => Promise<R>) => {
  const answers: R[] = []
  void ask().then(answer => answers.push(answer))
  await eventually(live, () => answers.length > 0)
  return answers[0]
}

const started = async ($: Engine, live: Live) => {
  await $.classic.SessionStart({ source: 'startup' })
  await answeredByCore(live, () => check($))
  await live.clock.settle()
  live.seen.hooks.length = 0
  return live
}

const decidedByBinaryEveryTime = async ($: Engine, { seen, clock }: Live) => {
  await $.classic.SessionStart({ source: 'startup' })
  for (let asks = 0; asks < ASKS_A_CORE_WOULD_HAVE_ANSWERED_WITHIN; asks += 1) {
    expect(await check($)).toEqual(liftedBy(BINARY_REASON))
    await clock.settle()
  }
  expect(seen.hooks.length).toBe(ASKS_A_CORE_WOULD_HAVE_ANSWERED_WITHIN)
  return seen
}

test('a plain ask is lifted with the reason of the binary', async ($, on) => {
  const { seen } = session(on)
  expect(await check($)).toEqual(liftedBy(BINARY_REASON))
  expect(seen.hooks.map(run => run.argv)).toEqual([[BIN, 'hook']])
  expect(seen.beneathAsked).toBe(1)
})

test('the binary reads a PreToolUse payload with the whole input, the sandbox switch included', async ($, on) => {
  const { seen } = session(on)
  const input = { command: 'git status', dangerouslyDisableSandbox: true, timeout: 5000 }
  await $.tool.check({ tool: 'Bash', input })
  expect(payloadsOf(seen.hooks)).toEqual([
    { hook_event_name: 'PreToolUse', tool_name: 'Bash', tool_input: input, permission_mode: 'plan' },
  ])
})

test('a command the binary stays silent on keeps its ask', async ($, on) => {
  const { seen } = session(on, { native: '' })
  expect(await check($)).toEqual(PLAIN_ASK)
  expect(seen.hooks.length).toBe(1)
})

test('an ask that names a rule, a hook or a setting stands, and the binary is not asked', async ($, on) => {
  const named = [
    { ...PLAIN_ASK, rule: 'Bash(git status:*)' },
    { ...PLAIN_ASK, hook: 'PreToolUse' },
    { ...PLAIN_ASK, setting: 'permissions.blockReadsOutsideWorkingDirectories' },
  ]
  const { seen, engine } = session(on)
  for (const verdict of named) {
    engine.verdict = verdict
    expect(await check($)).toEqual(verdict)
  }
  expect(seen.hooks).toEqual([])
})

test('an allow from beneath stands, as the command hook gives it, and the binary is not asked', async ($, on) => {
  const beneath = { decision: 'allow' as const, hook: 'PreToolUse' }
  const { seen } = session(on, { beneath })
  expect(await check($)).toEqual(beneath)
  expect(seen.hooks).toEqual([])
})

test('a deny from beneath stands, and the binary is not asked', async ($, on) => {
  const beneath = { decision: 'deny' as const, reason: 'no' }
  const { seen } = session(on, { beneath })
  expect(await check($)).toEqual(beneath)
  expect(seen.hooks).toEqual([])
})

test('another tool never reaches this hook', async ($, on) => {
  const { seen } = session(on)
  for (const tool of ['Read', 'Write', 'BashOutput', 'REPL', 'mcp__x__bash'])
    expect(await $.tool.check({ tool, input: { command: 'git status' } })).toEqual(PLAIN_ASK)
  expect(seen.hooks).toEqual([])
})

test('the mode of an unknown loop is sent as plan, and a known one as its last classic event gave', async ($, on) => {
  const { seen } = session(on)
  await check($)
  await $.classic.UserPromptSubmit({ prompt: 'go', permission_mode: 'acceptEdits' })
  await check($)
  await $.classic.UserPromptSubmit({ prompt: 'on' })
  await check($)
  expect(modesOf(seen.hooks)).toEqual(['plan', 'acceptEdits', 'acceptEdits'])
})

test('each classic event that carries a mode moves the mode of its loop', async ($, on) => {
  const { seen } = session(on)
  const call = { tool_name: 'Read', tool_input: { file_path: '/f' } }
  await $.classic.UserPromptSubmit({ prompt: 'go', permission_mode: 'default' })
  await check($)
  await $.classic.PostToolUse({ ...call, tool_response: {}, tool_use_id: 'u1', permission_mode: 'acceptEdits' })
  await check($)
  await $.classic.PermissionRequest({ ...call, permission_mode: 'auto' })
  await check($)
  const ofSubagent = { tool_response: {}, tool_use_id: 'u2', permission_mode: 'dontAsk', agent_id: 'a1' }
  await $.classic.PostToolUse({ ...call, ...ofSubagent })
  await check($)
  expect(modesOf(seen.hooks)).toEqual(['default', 'acceptEdits', 'auto', 'auto'])
})

test('a subagent call is sent the mode of its own loop, and plan until that loop was heard', async ($, on) => {
  const { seen } = session(on)
  await $.classic.UserPromptSubmit({ prompt: 'go', permission_mode: 'bypassPermissions' })
  expect(await $.tool.call({ tool: 'Bash', command: 'git status', agentId: 'a1' })).toEqual({ result: 'ran' })
  await $.classic.SubagentStart({ agent_id: 'a1', agent_type: 'general-purpose', permission_mode: 'default' })
  await $.tool.call({ tool: 'Bash', command: 'git status', agentId: 'a1' })
  await $.tool.call({ tool: 'Bash', command: 'git status' })
  expect(modesOf(seen.hooks)).toEqual(['plan', 'default', 'bypassPermissions'])
  expect(seen.toolsRun).toBe(3)
})

test('a host whose environment cannot be read leaves the ask as it is, and beneath is asked once', async ($, on) => {
  const { seen } = session(on, { isEnvReadable: false })
  expect(await check($)).toEqual(PLAIN_ASK)
  expect(seen.beneathAsked).toBe(1)
})

const planPrompt = ($: Engine, more: object = {}) =>
  $.classic.PermissionRequest({
    tool_name: 'Bash',
    tool_input: { command: 'git status' },
    permission_mode: 'plan',
    ...more,
  })

test('a plan-mode prompt is answered with the allow of the binary, which reads the prompt payload', async ($, on) => {
  const { seen } = session(on, { native: PROMPT_ALLOW_LINE })
  expect(await planPrompt($)).toEqual({ decision: { behavior: 'allow' } })
  expect(seen.hooks.map(run => run.argv)).toEqual([[BIN, 'hook']])
  expect(payloadsOf(seen.hooks)).toEqual([
    expect.objectContaining({
      hook_event_name: 'PermissionRequest',
      tool_name: 'Bash',
      tool_input: { command: 'git status' },
      permission_mode: 'plan',
    }),
  ])
  expect(seen.promptsBeneath).toBe(1)
})

test('a plan-mode prompt the binary stays silent on is left unanswered', async ($, on) => {
  const { seen } = session(on, { native: '' })
  expect(await planPrompt($)).toEqual({})
  expect(seen.hooks.length).toBe(1)
})

test('a PreToolUse allow is no answer to a prompt', async ($, on) => {
  session(on, { native: allowLine(BINARY_REASON) })
  expect(await planPrompt($)).toEqual({})
})

test('a prompt in another mode, or for another tool, is left alone and the binary is not asked', async ($, on) => {
  const { seen } = session(on, { native: PROMPT_ALLOW_LINE })
  for (const permission_mode of ['default', 'acceptEdits', 'auto', 'bypassPermissions'])
    expect(await planPrompt($, { permission_mode })).toEqual({})
  expect(await $.classic.PermissionRequest({ tool_name: 'Bash', tool_input: { command: 'git status' } })).toEqual({})
  expect(await planPrompt($, { tool_name: 'Write', tool_input: { file_path: '/f', content: '' } })).toEqual({})
  expect(seen.hooks).toEqual([])
  expect(seen.promptsBeneath).toBe(6)
})

test('a decision from beneath on the prompt stands', async ($, on) => {
  const prompt = { decision: { behavior: 'deny' as const, message: 'not in plan mode' } }
  session(on, { native: PROMPT_ALLOW_LINE, prompt })
  expect(await planPrompt($)).toEqual(prompt)
})

test('a session start takes the snapshot before any Bash call', async ($, on) => {
  const live = session(on, { snapshot: snapshotOf('first') })
  await $.classic.SessionStart({ source: 'startup' })
  await eventually(live, () => live.seen.snapshots === 2)
  expect(live.seen.snapshots).toBe(2)
  expect(live.seen.hooks).toEqual([])
  expect(live.seen.beneathAsked).toBe(0)
})

test('a loaded core lifts a plain ask with its own reason, and the binary is not started', async ($, on) => {
  const { seen } = await started($, session(on, { snapshot: snapshotOf('first'), core: coreCounting(2) }))
  expect(await check($)).toEqual(liftedBy(CORE_REASON))
  expect(seen.hooks).toEqual([])
  expect(seen.snapshots).toBe(2)
})

test('a loaded core answers a plan-mode prompt, and the binary is not started', async ($, on) => {
  const core = coreModule(
    [
      [LOAD_START, JSON.stringify({ rules: 2 })],
      [HOOK_START, JSON.stringify({ stdout: PROMPT_ALLOW_LINE })],
    ],
    JSON.stringify({ native: true }),
  )
  const live = session(on, { snapshot: snapshotOf('first'), core, native: '' })
  await $.classic.SessionStart({ source: 'startup' })
  expect(await answeredByCore(live, () => planPrompt($))).toEqual({ decision: { behavior: 'allow' } })
})

test('a core that counts other rules than the snapshot is never asked, and the binary decides', async ($, on) => {
  const live = session(on, { snapshot: snapshotOf('first', 2), core: coreCounting(3) })
  expect((await decidedByBinaryEveryTime($, live)).snapshots).toBe(2)
})

test('a snapshot over 1 MiB is not loaded, and the binary decides', async ($, on) => {
  const oversized = snapshotOf('x'.repeat(MIB))
  const seen = await decidedByBinaryEveryTime($, session(on, { snapshot: oversized, core: coreCounting(2) }))
  expect(seen.snapshots).toBe(2)
})

test('with NX_HOOKS_WASM=0 no snapshot is taken, and the binary decides', async ($, on) => {
  const live = session(on, { snapshot: snapshotOf('first'), core: coreCounting(2), env: ['NX_HOOKS_WASM=0'] })
  expect((await decidedByBinaryEveryTime($, live)).snapshots).toBe(0)
})

test('a binary too old for the snapshot verb decides by its hook verb, with no snapshot per call', async ($, on) => {
  const seen = await decidedByBinaryEveryTime($, session(on, { core: coreCounting(2) }))
  const onceAtTheStartAndOnceForTheNewCoreInstance = 2
  expect(seen.snapshots <= onceAtTheStartAndOnceForTheNewCoreInstance).toBe(true)
  expect(seen.snapshots >= 1).toBe(true)
})

const reloadsAfter = async ($: Engine, live: Live, change: (disk: Live['disk']) => void) => {
  const { seen, disk, clock } = await started($, live)
  const snapshotsBefore = seen.snapshots
  disk.snapshotRunMs = SLOW_RUN_MS
  change(disk)
  expect(await check($)).toEqual(liftedBy(CORE_REASON))
  expect(seen.hooks).toEqual([])
  await eventually(live, () => seen.snapshots > snapshotsBefore)
  expect(await check($)).toEqual(liftedBy(BINARY_REASON))
  expect(seen.hooks.length).toBe(1)
  await clock.advance(SLOW_RUN_MS)
  expect(await answeredByCore(live, () => check($))).toEqual(liftedBy(CORE_REASON))
  expect(seen.snapshots).toBe(snapshotsBefore + 1)
}

const loadable = (on: On) => session(on, { snapshot: snapshotOf('first'), core: coreCounting(2) })

test('a rewritten layer file is found after the answer: the next call is native, then one reload', async ($, on) => {
  await reloadsAfter($, loadable(on), disk => {
    disk.layer = disk.layer.map(file => (file.name === 'git.toml' ? { ...file, size: 130, mtimeMs: 2 } : file))
  })
})

test('a new file in a layer directory reloads', async ($, on) => {
  await reloadsAfter($, loadable(on), disk => {
    disk.layer = [...disk.layer, { name: 'rg.toml', kind: 'file', size: 60, mtimeMs: 2, isLink: false }]
  })
})

test('a rewritten file behind a link in a layer directory reloads', async ($, on) => {
  await reloadsAfter($, loadable(on), disk => {
    disk.linkedMtimeMs = 2
  })
})

test('a manifest link that points at another store path reloads', async ($, on) => {
  await reloadsAfter($, loadable(on), disk => {
    disk.manifest = '/nix/store/m2-layers/bash-safe'
  })
})

test('a tmp directory that no longer resolves reloads, since missing is a value too', async ($, on) => {
  await reloadsAfter($, loadable(on), disk => {
    disk.tmp = undefined
  })
})

test('a binary that resolves to another store path reloads, since its snapshot may differ', async ($, on) => {
  await reloadsAfter($, loadable(on), disk => {
    disk.binary = NEXT_STORE_BIN
  })
})

test('a check and a plan-mode prompt are answered while the watch list is still being read, once', async ($, on) => {
  const live = await started($, loadable(on))
  const { seen, disk, clock } = live
  const readsBefore = seen.fingerprints
  disk.watchReadMs = SLOW_READ_MS
  expect(await answeredWhileReadsSleep(live, () => check($))).toEqual(liftedBy(CORE_REASON))
  expect(await answeredWhileReadsSleep(live, () => planPrompt($))).toEqual({})
  expect(await answeredWhileReadsSleep(live, () => check($))).toEqual(liftedBy(CORE_REASON))
  await eventually(live, () => seen.fingerprints > readsBefore)
  expect(seen.fingerprints).toBe(readsBefore + 1)
  disk.watchReadMs = 0
  await clock.advance(SLOW_READ_MS)
  expect(await check($)).toEqual(liftedBy(CORE_REASON))
  await eventually(live, () => seen.fingerprints > readsBefore + 1)
  expect(seen.fingerprints).toBe(readsBefore + 2)
  expect(seen.hooks).toEqual([])
})

test('a verdict that is not a plain ask reads no watch path at all', async ($, on) => {
  const live = await started($, loadable(on))
  const { seen, engine, clock } = live
  const readsBefore = seen.fingerprints
  const standing = [
    { decision: 'allow' as const, hook: 'PreToolUse' },
    { decision: 'deny' as const, reason: 'no' },
    { ...PLAIN_ASK, rule: 'Bash(git status:*)' },
  ]
  for (const verdict of standing) {
    engine.verdict = verdict
    expect(await check($)).toEqual(verdict)
    await clock.settle()
  }
  expect(seen.fingerprints).toBe(readsBefore)
  engine.verdict = PLAIN_ASK
  await check($)
  await eventually(live, () => seen.fingerprints > readsBefore)
  expect(seen.fingerprints).toBe(readsBefore + 1)
})

test('a plan-mode prompt reads the watch list after its answer too', async ($, on) => {
  const live = await started($, loadable(on))
  const readsBefore = live.seen.fingerprints
  await planPrompt($)
  await eventually(live, () => live.seen.fingerprints > readsBefore)
  expect(live.seen.fingerprints).toBe(readsBefore + 1)
})

test('a call the native binary answers is revalidated too, so a policy held stale gets its reload', async ($, on) => {
  const live = session(on, { snapshot: snapshotOf('first') })
  expect(await check($)).toEqual(liftedBy(BINARY_REASON))
  await eventually(live, () => live.seen.snapshots === 2)
  expect(live.seen.snapshots).toBe(2)
})

test('an unchanged watch list keeps the core answering with no further snapshot', async ($, on) => {
  const live = await started($, loadable(on))
  const snapshotsBefore = live.seen.snapshots
  for (const _ of [1, 2, 3]) expect(await check($)).toEqual(liftedBy(CORE_REASON))
  expect(live.seen.hooks).toEqual([])
  expect(live.seen.snapshots).toBe(snapshotsBefore)
})

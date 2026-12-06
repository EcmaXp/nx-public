import { expect, mock, test } from 'claude-code/testing'
import type { Engine } from 'claude-code/testing'
import type { EngineInterface, On } from 'claude-code'
import { askWithFacts, neededPaths, parseHookOutput, runHook, runNative } from '../hooks/hook-output'
import type { AskCore, PathFacts } from '../hooks/hook-output'

type Run = { argv: readonly string[]; init?: { stdin?: string; timeoutMs?: number } }

const ok = (stdout: string) => parseHookOutput({ exitCode: 0, stdout, stderr: '' })
const ALLOW = '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow"}}'

const engineWith = (exit: () => Promise<{ exitCode: number; stdout: string; stderr: string }>) => {
  const runs: Run[] = []
  const $ = {
    process: {
      run: async (argv: readonly string[], init?: Run['init']) => {
        if (argv[0] === '/usr/bin/env') return { exitCode: 0, stdout: 'HOME=/Users/u\nPATH=/run/bin\n', stderr: '' }
        runs.push({ argv, init })
        return exit()
      },
    },
    fs: {
      stat: async (path: string) => {
        if (!path.startsWith('/run/bin/nx-')) throw new Error('no such file')
        return { kind: 'file', size: 1, mtimeMs: 0, isLink: false }
      },
    },
  }
  return { $: $ as unknown as EngineInterface, runs }
}

test('permission decisions map onto allow and deny, and an ask carries no decision', () => {
  const decide = (d: string) =>
    ok(`{"hookSpecificOutput":{"permissionDecision":"${d}","permissionDecisionReason":"why"}}`).decision
  expect(decide('allow')).toEqual({ allow: true, reason: 'why' })
  expect(decide('ask')).toEqual({})
  expect(decide('deny')).toEqual({ deny: 'why' })
})

test('an allow keeps the reason its hook gave, and an allow without one carries none', () => {
  const reasoned = ok(
    '{"hookSpecificOutput":{"permissionDecision":"allow","permissionDecisionReason":"safe command: git status"}}',
  )
  expect(reasoned.decision).toEqual({ allow: true, reason: 'safe command: git status' })
  expect(Object.keys(ok(ALLOW).decision)).toEqual(['allow'])
})

test('exit 2 blocks with stderr, any other failure is ignored as settings hooks are', () => {
  const blocked = parseHookOutput({ exitCode: 2, stdout: '', stderr: 'no\n' })
  expect(blocked).toEqual({ decision: { deny: 'no' } })
  expect(parseHookOutput({ exitCode: 1, stdout: '{"decision":"block"}', stderr: '' })).toEqual({ decision: {} })
  expect(ok('not json')).toEqual({ decision: {} })
  expect(ok('null')).toEqual({ decision: {} })
})

test('a PermissionRequest answer is kept apart from the PreToolUse decision', () => {
  const out = ok('{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}')
  expect(out.permissionRequest).toEqual({ behavior: 'allow' })
  expect(out.decision).toEqual({})
  expect(ok(ALLOW).permissionRequest).toBe(undefined)
})

test('a decision under another event is not a PermissionRequest answer', () => {
  const out = ok('{"hookSpecificOutput":{"hookEventName":"PreToolUse","decision":{"behavior":"allow"}}}')
  expect(out.permissionRequest).toBe(undefined)
})

test('the native binary reads the text on stdin and gets five seconds', async () => {
  const { $, runs } = engineWith(async () => ({ exitCode: 0, stdout: ALLOW, stderr: '' }))
  expect((await runNative($, 'nx-stdin', ['hook'], '{"tool_name":"Bash"}')).decision).toEqual({ allow: true })
  const init = { stdin: '{"tool_name":"Bash"}', timeoutMs: 5000 }
  expect(runs).toEqual([{ argv: ['/run/bin/nx-stdin', 'hook'], init }])
})

test('a missing binary parses as no output', async () => {
  const { $, runs } = engineWith(async () => ({ exitCode: 0, stdout: ALLOW, stderr: '' }))
  expect(await runNative($, 'absent', [], '{}')).toEqual({ decision: {} })
  expect(runs).toEqual([])
})

test('a run that fails to start or outlasts its time parses as no output', async () => {
  const { $ } = engineWith(async () => {
    throw new Error('timed out')
  })
  expect(await runNative($, 'nx-slow', [], '{}')).toEqual({ decision: {} })
})

test('with no core the hook runs the native binary with its arguments', async () => {
  const { $, runs } = engineWith(async () => ({ exitCode: 0, stdout: ALLOW, stderr: '' }))
  expect((await runHook($, 'nx-coreless', { args: ['hook'], text: '{}' })).decision).toEqual({ allow: true })
  expect(runs.map(run => run.argv)).toEqual([['/run/bin/nx-coreless', 'hook']])
})

const MAX_NEEDED_PATHS = 64
const HEADER = { op: 'hook', home: '/Users/u' }
const NEEDED = ['/work', '/work/notes']
const FACTS = { '/work': '/private/work', '/work/notes': null }
const NEED = { need: { paths: NEEDED } }
const DECIDED = { stdout: ALLOW }
const pathsFrom = (length: number) => Array.from({ length }, (_, i) => `/work/${i}`)

const coreAnswering = (...answers: readonly (Record<string, unknown> | undefined)[]) => {
  const headers: Record<string, unknown>[] = []
  const ask: AskCore = header => {
    headers.push(header)
    return answers[headers.length - 1]
  }
  return { ask, headers }
}

const gathering = (facts: PathFacts) => {
  const asked: (readonly string[])[] = []
  const gather = async (paths: readonly string[]) => {
    asked.push(paths)
    return facts
  }
  return { gather, asked }
}

test('a need names 1 to 64 paths, each a string that starts with a slash', () => {
  expect(neededPaths(NEED)).toEqual(NEEDED)
  expect(neededPaths({ need: { paths: pathsFrom(1) } })).toEqual(pathsFrom(1))
  expect(neededPaths({ need: { paths: pathsFrom(MAX_NEEDED_PATHS) } })).toEqual(pathsFrom(MAX_NEEDED_PATHS))
})

test('a need with no path, more than 64 paths, a relative path, or a path that is no string is not valid', () => {
  expect(neededPaths({ need: { paths: [] } })).toBe(undefined)
  expect(neededPaths({ need: { paths: pathsFrom(MAX_NEEDED_PATHS + 1) } })).toBe(undefined)
  expect(neededPaths({ need: { paths: ['/work', 'notes/todo.md'] } })).toBe(undefined)
  expect(neededPaths({ need: { paths: ['/work', ''] } })).toBe(undefined)
  expect(neededPaths({ need: { paths: ['/work', 7] } })).toBe(undefined)
})

test('a need whose paths are not a list, and an answer with no need, are not valid', () => {
  expect(neededPaths({ need: { paths: '/work' } })).toBe(undefined)
  expect(neededPaths({ need: { paths: { 0: '/work', length: 1 } } })).toBe(undefined)
  expect(neededPaths({ need: {} })).toBe(undefined)
  expect(neededPaths({ need: null })).toBe(undefined)
  expect(neededPaths({ need: true })).toBe(undefined)
  expect(neededPaths({ native: true })).toBe(undefined)
  expect(neededPaths(undefined)).toBe(undefined)
})

test('a need is gathered once, and the core is asked again with the facts as the last key of the header', async () => {
  const { ask, headers } = coreAnswering(NEED, DECIDED)
  const { gather, asked } = gathering(FACTS)
  expect(await askWithFacts(ask, HEADER, ask(HEADER), gather)).toBe(DECIDED)
  expect(asked).toEqual([NEEDED])
  expect(headers.map(header => JSON.stringify(header))).toEqual([
    '{"op":"hook","home":"/Users/u"}',
    '{"op":"hook","home":"/Users/u","paths":{"/work":"/private/work","/work/notes":null}}',
  ])
})

test('a second need is handed back as it is, and nothing is gathered for it', async () => {
  const again = { need: { paths: ['/work/notes/todo.md'] } }
  const { ask, headers } = coreAnswering(NEED, again)
  const { gather, asked } = gathering(FACTS)
  expect(await askWithFacts(ask, HEADER, ask(HEADER), gather)).toBe(again)
  expect(asked).toEqual([NEEDED])
  expect(headers.length).toBe(2)
})

test('an answer that already carries stdout is kept, even beside a need, and nothing is gathered', async () => {
  const decidedBesideNeed = { ...DECIDED, ...NEED }
  const { ask, headers } = coreAnswering(decidedBesideNeed)
  const { gather, asked } = gathering(FACTS)
  expect(await askWithFacts(ask, HEADER, ask(HEADER), gather)).toBe(decidedBesideNeed)
  expect(asked).toEqual([])
  expect(headers.length).toBe(1)
})

test('an invalid need, a native marker, and no answer come back as they are, with nothing gathered', async () => {
  for (const first of [{ need: { paths: [] } }, { native: true }, undefined]) {
    const { ask, headers } = coreAnswering(first)
    const { gather, asked } = gathering(FACTS)
    expect(await askWithFacts(ask, HEADER, ask(HEADER), gather)).toBe(first)
    expect(asked).toEqual([])
    expect(headers.length).toBe(1)
  }
})

test('a gatherer that rejects, or throws before it returns a promise, leaves the need unanswered', async () => {
  const rejecting = async () => Promise.reject(new Error('no facts'))
  const throwing = () => {
    throw new Error('no facts')
  }
  for (const gather of [rejecting, throwing]) {
    const { ask, headers } = coreAnswering(NEED, DECIDED)
    expect(await askWithFacts(ask, HEADER, ask(HEADER), gather)).toBe(NEED)
    expect(headers.length).toBe(1)
  }
})

const SCANNER = 'nx-comment-scan'
const SCANNER_BIN = `/run/bin/${SCANNER}`
const SCANNER_STORE = `/nix/store/abc-${SCANNER}-0.1.0`
const SCANNER_STORE_BIN = `${SCANNER_STORE}/bin/${SCANNER}`
const SCANNER_CORE_FILE = `${SCANNER_STORE}/share/${SCANNER}/hook.v1.wasm`
const MAX_PINGS = 2000
const PING = { session_id: 'ping', tool_name: 'Bash', tool_input: {}, tool_response: {}, tool_use_id: 'ping' }
const PING_BODY_START = '{"session_id":"ping"'
const PONG = '{"stdout":""}'
const CORE_OUTPUT = JSON.stringify({ hookSpecificOutput: { additionalContext: 'from the core' } })
const FROM_THE_CORE = JSON.stringify({ stdout: CORE_OUTPUT })
const FROM_THE_BINARY = JSON.stringify({ hookSpecificOutput: { additionalContext: 'from the binary' } })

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
const REQUESTS_AT = 8
const ANSWER_AT = 16
const REQUEST_AT = 4096

const blockAt = (at: number, length: number) => [0x42, ...sleb(at), 0x42, 32, 0x86, 0x42, ...sleb(length), 0x84]
const requestsSoFar = [0x41, REQUESTS_AT, 0x28, 0x02, 0x00]
const countRequest = [0x41, REQUESTS_AT, ...requestsSoFar, 0x41, 1, 0x6a, 0x36, 0x02, 0x00]

const answeringInTurn = (answers: readonly string[]) => {
  const starts = answers.map((_, i) => ANSWER_AT + bytesOf(answers.slice(0, i).join('')).length)
  const blocks = answers.map((answer, i) => blockAt(starts[i] ?? 0, bytesOf(answer).length))
  const last = blocks.length - 1
  const answerByTurn = blocks
    .slice(0, last)
    .reduceRight(
      (rest, block, i) => [...requestsSoFar, 0x41, i + 1, 0x46, 0x04, I64, ...block, 0x05, ...rest, 0x0b],
      blocks[last] ?? [],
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
    ...section(10, vec([body([0x41, ...sleb(REQUEST_AT)]), body([]), body([...countRequest, ...answerByTurn])])),
    ...section(11, vec([[0x00, 0x41, ...sleb(ANSWER_AT), 0x0b, ...vec(data.map(b => [b]))]])),
  ])
}

const ran = (stdout: string) => ({
  exitCode: 0,
  stdout,
  stderr: '',
  isStdoutTruncated: false,
  isStderrTruncated: false,
})
const fileOf = (size: number, realPath?: string) => ({
  kind: 'file' as const,
  size,
  mtimeMs: 0,
  isLink: false,
  realPath,
})
const base64Of = (bytes: Uint8Array) => (bytes as unknown as { toBase64(): string }).toBase64()

const scannerSession = (on: On, core: Uint8Array) => {
  const seen = { nativeRuns: 0, pingsToNative: 0 }
  const clock = mock.clock(on)
  on('process.run', (_, e) => {
    if (e.argv[0] === '/usr/bin/env') return { value: ran('HOME=/Users/u\nPATH=/run/bin\n') }
    if (e.argv[0] !== SCANNER_BIN) return { value: ran('') }
    const isPing = (e.init?.stdin ?? '').startsWith(PING_BODY_START)
    if (isPing) seen.pingsToNative += 1
    else seen.nativeRuns += 1
    return { value: ran(isPing ? '' : FROM_THE_BINARY) }
  })
  on('fs.stat', (_, e) => {
    if (e.path === SCANNER_BIN) return { value: fileOf(1, e.resolve ? SCANNER_STORE_BIN : undefined) }
    if (e.path === SCANNER_CORE_FILE) return { value: fileOf(core.length) }
    return { deny: 'no such file' }
  })
  on('fs.read', (_, e) => {
    const offset = e.offset ?? 0
    return { value: { base64: base64Of(core.subarray(offset, offset + (e.length ?? 0))) } }
  })
  on('wasm.compile', (_, e) => ({ value: { base64: e.base64 } }))
  on('ui.log', () => ({ value: undefined }))
  on('http.fetch', () => ({ value: { status: 200, ok: true, headers: {}, text: '' } }))
  on('classic.PostToolUse', () => ({ additionalContext: ['beneath'] }))
  return { seen, clock }
}

const answeredOnePing = async ($: Engine, { seen, clock }: ReturnType<typeof scannerSession>) => {
  for (let pings = 0; pings < MAX_PINGS; pings += 1) {
    const before = seen.pingsToNative
    await $.classic.PostToolUse(PING)
    const isAnsweredByCore = seen.pingsToNative === before
    if (isAnsweredByCore) return seen
    await clock.settle()
  }
  throw new Error('the core never answered a ping')
}

const scan = ($: Engine) =>
  $.classic.PostToolUse({ tool_name: 'Bash', tool_input: { command: 'ls' }, tool_response: {}, tool_use_id: 'u1' })

test('without a gatherer a need answer runs the native binary, and no second request is made', async ($, on) => {
  const core = answeringInTurn([PONG, JSON.stringify(NEED), FROM_THE_CORE])
  const seen = await answeredOnePing($, scannerSession(on, core))
  expect(await scan($)).toEqual({ additionalContext: ['beneath', 'from the binary'] })
  expect(seen.nativeRuns).toBe(1)
  expect(await scan($)).toEqual({ additionalContext: ['beneath', 'from the core'] })
  expect(seen.nativeRuns).toBe(1)
})

import { expect, mock, test } from 'claude-code/testing'
import type { Engine } from 'claude-code/testing'
import type { On } from 'claude-code'
import { MAX_BODY_BYTES, callCore, coreFileOf, createCores, encodeRequest, isCoreModule } from '../hooks/wasm'
import type { CoreExports, CoreSource } from '../hooks/wasm'

const SCANNER = 'nx-edit-scan'
const BIN = `/run/bin/${SCANNER}`
const GUARD_BIN = '/run/bin/nx-publish-guard'
const STORE = `/nix/store/abc-${SCANNER}-0.1.0`
const STORE_BIN = `${STORE}/bin/${SCANNER}`
const CORE_FILE = `${STORE}/share/${SCANNER}/hook.v1.wasm`
const NEXT_STORE_BIN = `/nix/store/def-${SCANNER}-0.2.0/bin/${SCANNER}`
const HOOK = { op: 'hook' }
const TWO_MIB = 2 * 1024 * 1024
const RECHECK_MS = 30_000
const WORD_BYTES = 4
const MAX_PINGS = 2000
const PING = { session_id: 'ping', tool_name: 'Bash', tool_input: {}, tool_response: {}, tool_use_id: 'ping' }
const PING_BODY_START = '{"session_id":"ping"'
const PING_REQUEST_START = `{"op":"hook"}\n${PING_BODY_START}`
const PONG = '{"stdout":""}'
const CORE_EXPORTS = [
  { name: 'memory', kind: 'memory' },
  { name: 'nx_alloc', kind: 'function' },
  { name: 'nx_free', kind: 'function' },
  { name: 'nx_call', kind: 'function' },
]

const encoder = new TextEncoder()
const decoder = new TextDecoder()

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
const TRAP = [0x00]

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

type CoreShape = { answer?: string; call?: number[]; hasImport?: boolean }

const coreModule = ({ answer = '', call, hasImport = false }: CoreShape) => {
  const data = bytesOf(answer + PONG)
  const answered = blockAt(ANSWER_AT, bytesOf(answer).length)
  const ponged = blockAt(ANSWER_AT + bytesOf(answer).length, bytesOf(PONG).length)
  const pongOrCall = [...requestStartsWith(PING_REQUEST_START), 0x04, I64, ...ponged, 0x05, ...(call ?? answered), 0x0b]
  const firstFunction = hasImport ? 1 : 0
  return new Uint8Array([
    ...[0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00],
    ...section(1, vec([signature([I32], [I32]), signature([I32, I32], []), signature([I32, I32], [I64])])),
    ...(hasImport ? section(2, vec([[...named('env'), ...named('tick'), 0x00, 1]])) : []),
    ...section(3, vec([[0], [1], [2]])),
    ...section(5, vec([[0x00, 1]])),
    ...section(
      7,
      vec([
        exported('memory', 0x02, 0),
        exported('nx_alloc', 0x00, firstFunction),
        exported('nx_free', 0x00, firstFunction + 1),
        exported('nx_call', 0x00, firstFunction + 2),
      ]),
    ),
    ...section(10, vec([body([0x41, ...sleb(REQUEST_AT)]), body([]), body(pongOrCall)])),
    ...section(11, vec([[0x00, 0x41, ...sleb(ANSWER_AT), 0x0b, ...vec(data.map(b => [b]))]])),
  ])
}

const padded = (module: Uint8Array, padding: number) => {
  const name = named('pad')
  const head = [0, ...uleb(name.length + padding), ...name]
  const bytes = new Uint8Array(module.length + head.length + padding)
  bytes.set(module)
  bytes.set(head, module.length)
  return bytes
}

const SCAN_OUTPUT = JSON.stringify({
  hookSpecificOutput: { hookEventName: 'PostToolUse', additionalContext: 'from the core' },
  systemMessage: 'the core says',
})
const NATIVE_OUTPUT = JSON.stringify({ hookSpecificOutput: { additionalContext: 'from the binary' } })
const ANSWERING = coreModule({ answer: JSON.stringify({ stdout: SCAN_OUTPUT }) })

const fakeCore = (respond: (request: string) => string, { growsOnCall = false } = {}) => {
  const live = new Map<number, number>()
  let buffer = new ArrayBuffer(1024)
  let top = 8
  const alloc = (len: number) => {
    const ptr = top
    top += Math.max(len, 1)
    live.set(ptr, len)
    return ptr
  }
  const grow = () => {
    const grown = new ArrayBuffer(buffer.byteLength * 2)
    new Uint8Array(grown).set(new Uint8Array(buffer))
    new Uint8Array(buffer).fill(0)
    buffer = grown
  }
  const exports: CoreExports = {
    memory: {
      get buffer() {
        return buffer
      },
    },
    nx_alloc: alloc,
    nx_free: (ptr, len) => {
      if (live.get(ptr) !== len) throw new Error('freed a block that was never handed out')
      live.delete(ptr)
    },
    nx_call: (ptr, len) => {
      const request = decoder.decode(new Uint8Array(buffer, ptr, len))
      if (growsOnCall) grow()
      const answer = encoder.encode(respond(request))
      const out = alloc(answer.length)
      new Uint8Array(buffer, out, answer.length).set(answer)
      return (BigInt(out) << 32n) | BigInt(answer.length)
    },
  }
  return { exports, live }
}

const requestOf = (text: string) => encodeRequest(HOOK, text) as Uint8Array

const fakeSource = (respond: (request: string) => string) => {
  const state = {
    realPath: STORE_BIN as string | undefined,
    hasCoreFile: true,
    respond,
    pathReads: 0,
    filesAsked: [] as string[],
    instances: 0,
    rejections: 0,
  }
  const source: CoreSource = {
    realPath: async () => {
      state.pathReads += 1
      return state.realPath
    },
    instantiator: async file => {
      state.filesAsked.push(file)
      if (state.rejections > 0) {
        state.rejections -= 1
        throw new Error('the core file could not be read')
      }
      if (!state.hasCoreFile) return undefined
      return async () => {
        const instance = (state.instances += 1)
        return fakeCore(request => state.respond(`${instance}:${request}`)).exports
      }
    },
  }
  return { state, source }
}

const echo = (request: string) => JSON.stringify({ stdout: request })
const unreachable = (): string => {
  throw new Error('unreachable')
}

const loaded = async (respond = echo, rejections = 0) => {
  const clock = { now: 0 }
  const cores = createCores(() => clock.now)
  const { state, source } = fakeSource(respond)
  state.rejections = rejections
  const ask = (text = 'body') => cores.ask(SCANNER, HOOK, text, source)
  ask()
  await cores.idle(SCANNER)
  return { clock, cores, state, ask }
}

test('the core file sits under the store root of the binary', () => {
  expect(coreFileOf(STORE_BIN, SCANNER)).toBe(CORE_FILE)
})

test('a binary outside the Nix store is never used for wasm', async () => {
  expect(coreFileOf(`/usr/local/bin/${SCANNER}`, SCANNER)).toBe(undefined)
  expect(coreFileOf(`/Users/u/nix/store/abc-x/bin/${SCANNER}`, SCANNER)).toBe(undefined)
  expect(coreFileOf('/nix/store/abc-x', SCANNER)).toBe(undefined)
  expect(coreFileOf(undefined, SCANNER)).toBe(undefined)
  const cores = createCores(() => 0)
  const { state, source } = fakeSource(echo)
  state.realPath = `/usr/local/bin/${SCANNER}`
  cores.ask(SCANNER, HOOK, 'body', source)
  await cores.idle(SCANNER)
  expect(cores.ask(SCANNER, HOOK, 'body', source)).toBe(undefined)
  expect(state.filesAsked).toEqual([])
})

test('a module with imports is refused', () => {
  expect(isCoreModule([], CORE_EXPORTS)).toBe(true)
  expect(isCoreModule([{ module: 'env', name: 'tick', kind: 'function' }], CORE_EXPORTS)).toBe(false)
})

test('a module that lacks one of the four exports, or exports it as another kind, is refused', () => {
  for (const missing of CORE_EXPORTS) expect(isCoreModule([], CORE_EXPORTS.filter(x => x !== missing))).toBe(false)
  expect(isCoreModule([], [...CORE_EXPORTS.slice(1), { name: 'memory', kind: 'function' }])).toBe(false)
})

test('a request is a one-line header, a newline, then the body', () => {
  expect(decoder.decode(encodeRequest({ op: 'load', home: '/Users/u' }, '{"a":1}\nsecond line'))).toBe(
    '{"op":"load","home":"/Users/u"}\n{"a":1}\nsecond line',
  )
})

test('a body over 1 MiB is not sent to a core, counted in bytes', () => {
  const headerBytes = '{"op":"hook"}\n'.length
  expect(encodeRequest(HOOK, 'x'.repeat(MAX_BODY_BYTES))?.length).toBe(headerBytes + MAX_BODY_BYTES)
  expect(encodeRequest(HOOK, 'x'.repeat(MAX_BODY_BYTES + 1))?.length).toBe(undefined)
  expect(encodeRequest(HOOK, '가'.repeat(MAX_BODY_BYTES / 2))?.length).toBe(undefined)
})

test('a call hands the request over, reads the answer and frees both blocks', () => {
  const { exports, live } = fakeCore(echo)
  expect(callCore(exports, requestOf('body'))).toEqual({ stdout: '{"op":"hook"}\nbody' })
  expect(live.size).toBe(0)
})

test('a call reads memory again after the core grows it', () => {
  const { exports } = fakeCore(echo, { growsOnCall: true })
  expect(callCore(exports, requestOf('body'))).toEqual({ stdout: '{"op":"hook"}\nbody' })
})

test('an answer keeps the keys a later core adds', () => {
  const { exports } = fakeCore(() => '{"rules":12,"stdout":""}')
  expect(callCore(exports, requestOf(''))).toEqual({ rules: 12, stdout: '' })
})

test('a response that is not a JSON object counts as a trap', () => {
  for (const response of ['', '[]', '"text"', 'null', '{"stdout":'])
    expect(() => callCore(fakeCore(() => response).exports, requestOf(''))).toThrow()
})

test('a failed allocation counts as a trap', () => {
  const { exports } = fakeCore(echo)
  expect(() => callCore({ ...exports, memory: exports.memory, nx_alloc: () => 0 }, requestOf(''))).toThrow()
})

test('no core answers until the background load ends, so the first call is not held up', async () => {
  const cores = createCores(() => 0)
  const { source } = fakeSource(echo)
  expect(cores.ask(SCANNER, HOOK, 'body', source)).toBe(undefined)
  await cores.idle(SCANNER)
  expect(cores.ask(SCANNER, HOOK, 'body', source)).toEqual({ stdout: '1:{"op":"hook"}\nbody' })
})

test('warming loads a core before the first call', async () => {
  const cores = createCores(() => 0)
  const { source } = fakeSource(echo)
  cores.warm(SCANNER, source)
  await cores.idle(SCANNER)
  expect(cores.ask(SCANNER, HOOK, 'body', source)).toEqual({ stdout: '1:{"op":"hook"}\nbody' })
})

test('a trap sends the call to the native binary and a fresh instance takes the next call', async () => {
  const { cores, state, ask } = await loaded()
  state.respond = unreachable
  expect(ask()).toBe(undefined)
  state.respond = echo
  expect(ask()).toBe(undefined)
  await cores.idle(SCANNER)
  expect(ask()).toEqual({ stdout: '2:{"op":"hook"}\nbody' })
})

test('three traps disable a core for the rest of the session', async () => {
  const { clock, cores, state, ask } = await loaded(unreachable)
  for (const _ of [1, 2, 3]) {
    expect(ask()).toBe(undefined)
    await cores.idle(SCANNER)
  }
  expect(state.instances).toBe(3)
  state.respond = echo
  state.realPath = NEXT_STORE_BIN
  clock.now += RECHECK_MS
  expect(ask()).toBe(undefined)
  await cores.idle(SCANNER)
  expect(ask()).toBe(undefined)
  expect(state.instances).toBe(3)
  expect(state.pathReads).toBe(1)
})

test('the generation changes when the instance is replaced: first load, trap, new store path', async () => {
  const clock = { now: 0 }
  const cores = createCores(() => clock.now)
  const { state, source } = fakeSource(echo)
  const ask = () => cores.ask(SCANNER, HOOK, 'body', source)
  expect(cores.generation(SCANNER)).toBe(0)
  ask()
  await cores.idle(SCANNER)
  expect(cores.generation(SCANNER)).toBe(1)
  state.respond = unreachable
  ask()
  state.respond = echo
  await cores.idle(SCANNER)
  expect(cores.generation(SCANNER)).toBe(2)
  state.realPath = NEXT_STORE_BIN
  clock.now += RECHECK_MS
  ask()
  await cores.idle(SCANNER)
  expect(cores.generation(SCANNER)).toBe(3)
  ask()
  await cores.idle(SCANNER)
  expect(cores.generation(SCANNER)).toBe(3)
})

test('the real path is read again only after 30 s', async () => {
  const { clock, cores, state, ask } = await loaded()
  clock.now += RECHECK_MS - 1
  ask()
  await cores.idle(SCANNER)
  expect(state.pathReads).toBe(1)
  clock.now += 1
  ask()
  ask()
  await cores.idle(SCANNER)
  expect(state.pathReads).toBe(2)
  expect(state.instances).toBe(1)
})

test('a new store path replaces the core in the background while the old one still answers', async () => {
  const { clock, cores, state, ask } = await loaded()
  state.realPath = NEXT_STORE_BIN
  clock.now += RECHECK_MS
  expect(ask()).toEqual({ stdout: '1:{"op":"hook"}\nbody' })
  await cores.idle(SCANNER)
  expect(ask()).toEqual({ stdout: '2:{"op":"hook"}\nbody' })
  expect(state.filesAsked).toEqual([CORE_FILE, coreFileOf(NEXT_STORE_BIN, SCANNER)])
})

test('a store path without a core file drops the core, as an older build has none', async () => {
  const { clock, cores, state, ask } = await loaded()
  state.realPath = NEXT_STORE_BIN
  state.hasCoreFile = false
  clock.now += RECHECK_MS
  ask()
  await cores.idle(SCANNER)
  expect(ask()).toBe(undefined)
  expect(state.instances).toBe(1)
})

test('a core file that could not be read is read again after 30 s', async () => {
  const { clock, cores, state, ask } = await loaded(echo, 1)
  expect(ask()).toBe(undefined)
  expect(state.instances).toBe(0)
  clock.now += RECHECK_MS
  expect(ask()).toBe(undefined)
  await cores.idle(SCANNER)
  expect(ask()).toEqual({ stdout: '1:{"op":"hook"}\nbody' })
  expect(state.instances).toBe(1)
  expect(state.filesAsked).toEqual([CORE_FILE, CORE_FILE])
})

test('a core that could not be read is not asked for again before 30 s', async () => {
  const { clock, cores, state, ask } = await loaded(echo, 1)
  clock.now += RECHECK_MS - 1
  ask()
  await cores.idle(SCANNER)
  expect(ask()).toBe(undefined)
  expect(state.filesAsked.length).toBe(1)
})

test('a rejected load of a new store path drops the old core', async () => {
  const { clock, cores, state, ask } = await loaded()
  state.realPath = NEXT_STORE_BIN
  state.rejections = 1
  clock.now += RECHECK_MS
  expect(ask()).toEqual({ stdout: '1:{"op":"hook"}\nbody' })
  await cores.idle(SCANNER)
  expect(ask()).toBe(undefined)
  expect(state.instances).toBe(1)
  clock.now += RECHECK_MS
  ask()
  await cores.idle(SCANNER)
  expect(ask()).toEqual({ stdout: '2:{"op":"hook"}\nbody' })
  const nextCoreFile = coreFileOf(NEXT_STORE_BIN, SCANNER)
  expect(state.filesAsked).toEqual([CORE_FILE, nextCoreFile, nextCoreFile])
})

test('a rollback after a rejected load brings the old core back', async () => {
  const { clock, cores, state, ask } = await loaded()
  state.realPath = NEXT_STORE_BIN
  state.rejections = 1
  clock.now += RECHECK_MS
  ask()
  await cores.idle(SCANNER)
  state.realPath = STORE_BIN
  clock.now += RECHECK_MS
  ask()
  await cores.idle(SCANNER)
  expect(ask()).toEqual({ stdout: '2:{"op":"hook"}\nbody' })
})

test('with wasm switched off there is no real path and nothing is ever loaded', async () => {
  const cores = createCores(() => 0)
  const { state, source } = fakeSource(echo)
  state.realPath = undefined
  cores.warm(SCANNER, source)
  cores.ask(SCANNER, HOOK, 'body', source)
  await cores.idle(SCANNER)
  expect(cores.ask(SCANNER, HOOK, 'body', source)).toBe(undefined)
  expect(state.filesAsked).toEqual([])
  expect(cores.generation(SCANNER)).toBe(0)
})

type World = { env?: string[]; realPath?: string; core?: Uint8Array }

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

const session = (on: On, { env = [], realPath = STORE_BIN, core }: World) => {
  const seen = { nativeRuns: 0, pingsToNative: 0, resolves: 0, reads: [] as [number, number][], logs: [] as string[] }
  const clock = mock.clock(on)
  on('process.run', (_, e) => {
    if (e.argv[0] === '/usr/bin/env') return { value: ran(['HOME=/Users/u', 'PATH=/run/bin', ...env].join('\n')) }
    if (e.argv[0] !== BIN) return { value: ran('') }
    const isPing = (e.init?.stdin ?? '').startsWith(PING_BODY_START)
    if (isPing) seen.pingsToNative += 1
    else seen.nativeRuns += 1
    return { value: ran(isPing ? '' : NATIVE_OUTPUT) }
  })
  on('fs.stat', (_, e) => {
    if (e.path === BIN && e.resolve) seen.resolves += 1
    if (e.path === BIN) return { value: fileOf(1, e.resolve ? realPath : undefined) }
    if (e.path === CORE_FILE && core) return { value: fileOf(core.length) }
    if (e.path === GUARD_BIN) return { value: fileOf(1) }
    return { deny: 'no such file' }
  })
  on('fs.read', (_, e) => {
    const offset = e.offset ?? 0
    const length = e.length ?? 0
    seen.reads.push([offset, length])
    return { value: { base64: base64Of((core ?? new Uint8Array()).subarray(offset, offset + length)) } }
  })
  on('wasm.compile', (_, e) => ({ value: { base64: e.base64 } }))
  on('ui.log', (_, e) => {
    seen.logs.push(e.text)
    return { value: undefined }
  })
  on('http.fetch', () => ({ value: { status: 200, ok: true, headers: {}, text: '' } }))
  on('classic.SessionStart', () => ({}))
  on('classic.PostToolUse', () => ({ additionalContext: ['beneath'] }))
  return { seen, clock }
}

type Session = ReturnType<typeof session>

const started = async ($: Engine, { clock }: Session) => {
  await $.classic.SessionStart({ source: 'startup' })
  await clock.settle()
}

const coreAnswers = async ($: Engine, { seen, clock }: Session) => {
  for (let pings = 0; pings < MAX_PINGS; pings += 1) {
    const before = seen.pingsToNative
    await $.classic.PostToolUse(PING)
    const isAnsweredByCore = seen.pingsToNative === before
    if (isAnsweredByCore) return
    await clock.settle()
  }
  throw new Error('the core never answered a ping')
}

const warmed = async ($: Engine, world: Session) => {
  await started($, world)
  await coreAnswers($, world)
}

const scan = ($: Engine, tool_response: unknown = {}) =>
  $.classic.PostToolUse({ tool_name: 'Bash', tool_input: { command: 'ls' }, tool_response, tool_use_id: 'u1' })

test('a stdout answer from the core is parsed like a native run, and the binary is not started', async ($, on) => {
  const { seen, clock } = session(on, { core: ANSWERING })
  await warmed($, { seen, clock })
  expect(await scan($)).toEqual({ additionalContext: ['beneath', 'from the core'] })
  expect(seen.logs).toEqual(['the core says'])
  expect(seen.nativeRuns).toBe(0)
})

test('a native marker runs the native binary', async ($, on) => {
  const { seen, clock } = session(on, { core: coreModule({ answer: '{"native":true}' }) })
  await warmed($, { seen, clock })
  expect(await scan($)).toEqual({ additionalContext: ['beneath', 'from the binary'] })
  expect(seen.nativeRuns).toBe(1)
})

test('a trap runs the native binary', async ($, on) => {
  const { seen, clock } = session(on, { core: coreModule({ call: TRAP }) })
  await warmed($, { seen, clock })
  expect(await scan($)).toEqual({ additionalContext: ['beneath', 'from the binary'] })
  expect(seen.nativeRuns).toBe(1)
})

test('a large Bash response keeps the scan in the core', async ($, on) => {
  const { seen, clock } = session(on, { core: ANSWERING })
  await warmed($, { seen, clock })
  const oversized = { stdout: 'x'.repeat(MAX_BODY_BYTES) }
  expect(await scan($, oversized)).toEqual({ additionalContext: ['beneath', 'from the core'] })
  expect(seen.nativeRuns).toBe(0)
})

test('an oversized Bash command still runs the native binary', async ($, on) => {
  const { seen, clock } = session(on, { core: ANSWERING })
  await warmed($, { seen, clock })
  const tool_input = { command: 'x'.repeat(MAX_BODY_BYTES) }
  const result = await $.classic.PostToolUse({ tool_name: 'Bash', tool_input, tool_response: {}, tool_use_id: 'u1' })
  expect(result).toEqual({ additionalContext: ['beneath', 'from the binary'] })
  expect(seen.nativeRuns).toBe(1)
})

test('a module with imports is not used, and the native binary runs', async ($, on) => {
  const importing = coreModule({ answer: JSON.stringify({ stdout: SCAN_OUTPUT }), hasImport: true })
  const { seen, clock } = session(on, { core: importing })
  await started($, { seen, clock })
  expect(await scan($)).toEqual({ additionalContext: ['beneath', 'from the binary'] })
  expect(seen.reads.length).toBe(1)
  expect(seen.nativeRuns).toBe(1)
})

test('a binary outside the Nix store has no core file read', async ($, on) => {
  const { seen, clock } = session(on, { core: ANSWERING, realPath: `/usr/local/bin/${SCANNER}` })
  await started($, { seen, clock })
  expect(await scan($)).toEqual({ additionalContext: ['beneath', 'from the binary'] })
  expect(seen.resolves).toBe(1)
  expect(seen.reads).toEqual([])
})

test('a store path with no core file runs the native binary, silently', async ($, on) => {
  const { seen, clock } = session(on, {})
  await started($, { seen, clock })
  expect(await scan($)).toEqual({ additionalContext: ['beneath', 'from the binary'] })
  expect(seen.reads).toEqual([])
  expect(seen.logs).toEqual([])
})

test('NX_HOOKS_WASM=0 turns wasm off: the binary is not even resolved', async ($, on) => {
  const { seen, clock } = session(on, { core: ANSWERING, env: ['NX_HOOKS_WASM=0'] })
  await started($, { seen, clock })
  expect(await scan($)).toEqual({ additionalContext: ['beneath', 'from the binary'] })
  expect(seen.resolves).toBe(0)
  expect(seen.reads).toEqual([])
})

test('a core file is read in ranges of at most 2 MiB and put back together', async ($, on) => {
  const { seen, clock } = session(on, { core: padded(ANSWERING, TWO_MIB) })
  await warmed($, { seen, clock })
  expect(await scan($)).toEqual({ additionalContext: ['beneath', 'from the core'] })
  expect(seen.reads).toEqual([
    [0, TWO_MIB],
    [TWO_MIB, TWO_MIB],
  ])
})

test('without a warm start the first call runs the native binary while the core loads', async ($, on) => {
  const { seen, clock } = session(on, { core: ANSWERING })
  expect(await scan($)).toEqual({ additionalContext: ['beneath', 'from the binary'] })
  await coreAnswers($, { seen, clock })
  expect(await scan($)).toEqual({ additionalContext: ['beneath', 'from the core'] })
  expect(seen.nativeRuns).toBe(1)
})

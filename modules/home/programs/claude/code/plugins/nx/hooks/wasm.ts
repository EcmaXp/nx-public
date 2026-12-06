import type { EngineInterface } from 'claude-code'
import { binaryOf, hostOf } from './host'

const STORE_ROOT_SEGMENTS = 4
const READ_CHUNK_BYTES = 2 * 1024 * 1024
const RECHECK_MS = 30_000
const MAX_TRAPS = 3
const CORE_EXPORT_KINDS = { memory: 'memory', nx_alloc: 'function', nx_free: 'function', nx_call: 'function' }

export const MAX_BODY_BYTES = 1024 * 1024

export type CoreExports = {
  memory: { readonly buffer: ArrayBuffer }
  nx_alloc(len: number): number
  nx_free(ptr: number, len: number): void
  nx_call(ptr: number, len: number): bigint
}
export type CoreAnswer = Record<string, unknown>
export type Instantiate = () => Promise<CoreExports>
export type CoreSource = {
  realPath(): Promise<string | undefined>
  instantiator(file: string): Promise<Instantiate | undefined>
}

type Slot = {
  realPath?: string
  instantiate?: Instantiate
  exports?: CoreExports
  generation: number
  traps: number
  checkedAt?: number
  work: Promise<void>
}
type Base64Decoder = { fromBase64(base64: string): Uint8Array }

const encoder = new TextEncoder()
const decoder = new TextDecoder()

export const coreFileOf = (realPath: string | undefined, name: string) => {
  const segments = realPath?.split('/') ?? []
  const [root, nix, store, entry] = segments
  const isUnderStoreEntry = root === '' && nix === 'nix' && store === 'store' && !!entry
  const isInNixStore = isUnderStoreEntry && segments.length > STORE_ROOT_SEGMENTS
  return isInNixStore ? `${segments.slice(0, STORE_ROOT_SEGMENTS).join('/')}/share/${name}/hook.v1.wasm` : undefined
}

export const isCoreModule = (imports: readonly unknown[], exports: readonly { name: string; kind: string }[]) =>
  imports.length === 0 &&
  Object.entries(CORE_EXPORT_KINDS).every(([name, kind]) => exports.some(x => x.name === name && x.kind === kind))

export const encodeRequest = (header: Record<string, unknown>, text: string) => {
  if (text.length > MAX_BODY_BYTES) return undefined
  const body = encoder.encode(text)
  if (body.length > MAX_BODY_BYTES) return undefined
  const head = encoder.encode(`${JSON.stringify(header)}\n`)
  const request = new Uint8Array(head.length + body.length)
  request.set(head)
  request.set(body, head.length)
  return request
}

export function callCore(x: CoreExports, request: Uint8Array): CoreAnswer {
  const ptr = x.nx_alloc(request.length) >>> 0
  if (ptr === 0) throw new Error('nx_alloc failed')
  new Uint8Array(x.memory.buffer, ptr, request.length).set(request)
  const packed = BigInt.asUintN(64, x.nx_call(ptr, request.length))
  x.nx_free(ptr, request.length)
  const outPtr = Number(packed >> 32n)
  const outLen = Number(packed & 0xffffffffn)
  const text = decoder.decode(new Uint8Array(x.memory.buffer, outPtr, outLen))
  x.nx_free(outPtr, outLen)
  const answer: unknown = JSON.parse(text)
  const isJsonObject = typeof answer === 'object' && answer !== null && !Array.isArray(answer)
  if (!isJsonObject) throw new Error('the core answered no JSON object')
  return answer as CoreAnswer
}

export function createCores(now: () => number) {
  const slots = new Map<string, Slot>()

  const slotOf = (name: string) => {
    let slot = slots.get(name)
    if (!slot) slots.set(name, (slot = { generation: 0, traps: 0, work: Promise.resolve() }))
    return slot
  }

  const inBackground = (slot: Slot, job: () => Promise<void>) => {
    slot.work = slot.work.then(job).catch(() => {})
  }

  const install = async (slot: Slot) => {
    slot.exports = await slot.instantiate?.()
    if (slot.exports) slot.generation += 1
  }

  const follow = async (name: string, slot: Slot, source: CoreSource) => {
    const realPath = await source.realPath()
    if (realPath === slot.realPath) return
    const file = coreFileOf(realPath, name)
    let instantiate: Instantiate | undefined
    try {
      instantiate = file ? await source.instantiator(file) : undefined
    } catch {
      slot.exports = undefined
      slot.instantiate = undefined
      slot.realPath = undefined
      return
    }
    slot.realPath = realPath
    slot.exports = undefined
    slot.instantiate = instantiate
    await install(slot)
  }

  const revive = async (slot: Slot) => {
    if (!slot.exports) await install(slot)
  }

  const followWhenDue = (name: string, slot: Slot, source: CoreSource) => {
    const checkedAt = now()
    const isCheckDue = slot.checkedAt === undefined || checkedAt - slot.checkedAt >= RECHECK_MS
    if (!isCheckDue) return
    slot.checkedAt = checkedAt
    inBackground(slot, () => follow(name, slot, source))
  }

  const trapped = (slot: Slot) => {
    slot.exports = undefined
    slot.traps += 1
    if (slot.traps >= MAX_TRAPS) slot.instantiate = undefined
    else inBackground(slot, () => revive(slot))
  }

  const ask = (name: string, header: Record<string, unknown>, text: string, source: CoreSource) => {
    const slot = slotOf(name)
    if (slot.traps >= MAX_TRAPS) return undefined
    followWhenDue(name, slot, source)
    const request = slot.exports && encodeRequest(header, text)
    if (!slot.exports || !request) return undefined
    try {
      return callCore(slot.exports, request)
    } catch {
      trapped(slot)
      return undefined
    }
  }

  const warm = (name: string, source: CoreSource) => {
    const slot = slotOf(name)
    if (slot.traps < MAX_TRAPS) followWhenDue(name, slot, source)
  }

  return {
    ask,
    warm,
    generation: (name: string) => slots.get(name)?.generation ?? 0,
    idle: (name: string) => slotOf(name).work,
  }
}

async function realPathOf($: EngineInterface, name: string) {
  if (!(await hostOf($)).wasm) return undefined
  const bin = await binaryOf($, name)
  if (!bin) return undefined
  return $.fs.stat(bin, { resolve: true }).then(
    s => s.realPath,
    () => undefined,
  )
}

async function readBytes($: EngineInterface, file: string, size: number) {
  const offsets = Array.from({ length: Math.ceil(size / READ_CHUNK_BYTES) }, (_, i) => i * READ_CHUNK_BYTES)
  const chunks = await Promise.all(
    offsets.map(async offset => {
      const { base64 } = await $.fs.read(file, { as: 'bytes', offset, length: READ_CHUNK_BYTES })
      return (Uint8Array as unknown as Base64Decoder).fromBase64(base64)
    }),
  )
  const bytes = new Uint8Array(size)
  let filled = 0
  for (const chunk of chunks) {
    bytes.set(chunk, filled)
    filled += chunk.length
  }
  return bytes
}

async function instantiatorOf($: EngineInterface, file: string): Promise<Instantiate | undefined> {
  const size = await $.fs.stat(file).then(
    s => (s.kind === 'file' ? s.size : 0),
    () => 0,
  )
  if (!size) return undefined
  const module = await $.wasm.compile(await readBytes($, file, size))
  if (!isCoreModule(WebAssembly.Module.imports(module), WebAssembly.Module.exports(module))) return undefined
  return async () => (await WebAssembly.instantiate(module)).exports as unknown as CoreExports
}

function sourceOf($: EngineInterface, name: string): CoreSource {
  return {
    realPath: () => realPathOf($, name),
    instantiator: file => instantiatorOf($, file),
  }
}

const cores = createCores(Date.now)

export function askCore($: EngineInterface, name: string, header: Record<string, unknown>, text: string) {
  return cores.ask(name, header, text, sourceOf($, name))
}

export function warmCore($: EngineInterface, name: string) {
  cores.warm(name, sourceOf($, name))
}

export function coreGeneration(name: string) {
  return cores.generation(name)
}

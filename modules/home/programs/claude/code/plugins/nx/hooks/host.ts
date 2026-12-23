import type { EngineInterface } from 'claude-code'

const FORWARDED_ENV = /^(SIDEPULSE_AGENT_ORIGIN(_KIND)?|TERM_PROGRAM|XDG_STATE_HOME|VSCODE_\w+)$/
const VIBE_ISLAND_HELPER = 'Contents/Helpers/vibe-island-bridge'

export type Host = {
  socket: string
  sidepulseLog: string
  forwarded: Record<string, string>
  vibeIslandBridges: string[]
  vibeIslandSockets: string[]
  path: string[]
  home: string
  wasm: boolean
}

export const parseEnv = (text: string): Host => {
  const env: Record<string, string> = {}
  for (const line of text.split('\n')) {
    const eq = line.indexOf('=')
    if (eq > 0) env[line.slice(0, eq)] = line.slice(eq + 1)
  }
  const state = env.XDG_STATE_HOME || `${env.HOME}/.local/state`
  return {
    socket: env.NX_HOOKD_SOCKET || `${env.HOME}/.local/state/nx/hookd.sock`,
    sidepulseLog: `${state}/sidepulse/agent-monitor/claude.jsonl`,
    forwarded: Object.fromEntries(Object.entries(env).filter(([key]) => FORWARDED_ENV.test(key))),
    vibeIslandBridges: env.NX_VIBE_ISLAND_BIN
      ? [env.NX_VIBE_ISLAND_BIN]
      : [
          `/Applications/Vibe Island.app/${VIBE_ISLAND_HELPER}`,
          `/Applications/vibe-island.app/${VIBE_ISLAND_HELPER}`,
          `${env.HOME}/Applications/Vibe Island.app/${VIBE_ISLAND_HELPER}`,
          `${env.HOME}/.vibe-island/bin/vibe-island-bridge`,
        ],
    vibeIslandSockets: env.NX_VIBE_ISLAND_BIN
      ? []
      : [env.VIBE_ISLAND_SOCKET, `${env.HOME}/.vibe-island/run/vibe-island.sock`].filter((p): p is string => !!p),
    path: (env.PATH ?? '').split(':').filter(Boolean),
    home: env.HOME ?? '',
    wasm: env.NX_HOOKS_WASM !== '0',
  }
}

export async function firstFile($: EngineInterface, paths: readonly string[]) {
  for (const path of paths) {
    const isFile = await $.fs.stat(path).then(
      s => s.kind === 'file',
      () => false,
    )
    if (isFile) return path
  }
  return undefined
}

export async function anySocket($: EngineInterface, paths: readonly string[]) {
  for (const path of paths) {
    const isOther = await $.fs.stat(path).then(
      s => s.kind === 'other',
      () => false,
    )
    if (isOther) return true
  }
  return false
}

const LOOKUP_RETRY_MS = 30_000

export type LookupSource = {
  readHost(): Promise<Host>
  firstFile(paths: readonly string[]): Promise<string | undefined>
}

type BinaryLookup = { found: Promise<string | undefined>; missingAt?: number }

export function createLookups(now: () => number) {
  let host: Promise<Host> | undefined
  const binaries = new Map<string, BinaryLookup>()

  const hostOf = (source: LookupSource) => {
    if (host) return host
    const reading = source.readHost()
    host = reading
    reading.catch(() => {
      if (host === reading) host = undefined
    })
    return reading
  }

  const findBinary = async (name: string, source: LookupSource) =>
    source.firstFile((await hostOf(source)).path.map(dir => `${dir}/${name}`))

  const lookUp = (name: string, source: LookupSource) => {
    const lookup: BinaryLookup = { found: findBinary(name, source) }
    binaries.set(name, lookup)
    lookup.found.then(
      bin => {
        if (bin === undefined) lookup.missingAt = now()
      },
      () => {
        if (binaries.get(name) === lookup) binaries.delete(name)
      },
    )
    return lookup.found
  }

  const binaryOf = (name: string, source: LookupSource) => {
    const held = binaries.get(name)
    const isRetryDue = held?.missingAt !== undefined && now() - held.missingAt >= LOOKUP_RETRY_MS
    return held && !isRetryDue ? held.found : lookUp(name, source)
  }

  return { hostOf, binaryOf }
}

async function readHost($: EngineInterface) {
  return parseEnv((await $.process.run(['/usr/bin/env'])).stdout)
}

export function lookupSourceOf($: EngineInterface): LookupSource {
  return {
    readHost: () => readHost($),
    firstFile: paths => firstFile($, paths),
  }
}

const lookups = createLookups(Date.now)

export function hostOf($: EngineInterface) {
  return lookups.hostOf(lookupSourceOf($))
}

export function binaryOf($: EngineInterface, name: string) {
  return lookups.binaryOf(name, lookupSourceOf($))
}

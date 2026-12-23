import { expect, test } from 'claude-code/testing'
import type { EngineInterface } from 'claude-code'
import { createLookups, lookupSourceOf } from '../hooks/host'

const HOME = '/Users/u'
const TOOL = 'nx-tool'
const TOOL_BIN = `/run/bin/${TOOL}`
const LOOKUP_RETRY_MS = 30_000
const UNREADABLE = 'unreadable'

const machine = () => {
  const state = { isEnvReadable: true, isToolInstalled: true, now: 0, envReads: 0, stats: 0 }
  const $ = {
    process: {
      run: async () => {
        state.envReads += 1
        if (!state.isEnvReadable) throw new Error('no env')
        return { exitCode: 0, stdout: `HOME=${HOME}\nPATH=/run/bin\n`, stderr: '' }
      },
    },
    fs: {
      stat: async (path: string) => {
        state.stats += 1
        if (path !== TOOL_BIN || !state.isToolInstalled) throw new Error('no such file')
        return { kind: 'file', size: 1, mtimeMs: 0, isLink: false }
      },
    },
  }
  return { source: lookupSourceOf($ as unknown as EngineInterface), state, ...createLookups(() => state.now) }
}

test('an environment that could not be read is read again at the next call', async () => {
  const { source, state, hostOf } = machine()
  state.isEnvReadable = false
  expect(await hostOf(source).then(host => host.home, () => UNREADABLE)).toBe(UNREADABLE)
  state.isEnvReadable = true
  expect((await hostOf(source)).home).toBe(HOME)
  expect(state.envReads).toBe(2)
})

test('an environment that was read is not read again', async () => {
  const { source, state, hostOf } = machine()
  expect((await hostOf(source)).home).toBe(HOME)
  expect((await hostOf(source)).home).toBe(HOME)
  expect(state.envReads).toBe(1)
})

test('a binary that is missing is looked up again only after 30 s', async () => {
  const { source, state, binaryOf } = machine()
  state.isToolInstalled = false
  expect(await binaryOf(TOOL, source)).toBe(undefined)
  state.isToolInstalled = true
  state.now = LOOKUP_RETRY_MS - 1
  expect(await binaryOf(TOOL, source)).toBe(undefined)
  expect(state.stats).toBe(1)
  state.now = LOOKUP_RETRY_MS
  expect(await binaryOf(TOOL, source)).toBe(TOOL_BIN)
  expect(state.stats).toBe(2)
})

test('a lookup that failed is tried again at the next call', async () => {
  const { source, state, binaryOf } = machine()
  state.isEnvReadable = false
  expect(await binaryOf(TOOL, source).catch(() => UNREADABLE)).toBe(UNREADABLE)
  state.isEnvReadable = true
  expect(await binaryOf(TOOL, source)).toBe(TOOL_BIN)
})

test('a binary that was found is never looked up again', async () => {
  const { source, state, binaryOf } = machine()
  expect(await binaryOf(TOOL, source)).toBe(TOOL_BIN)
  state.isToolInstalled = false
  state.now = 10 * LOOKUP_RETRY_MS
  expect(await binaryOf(TOOL, source)).toBe(TOOL_BIN)
  expect(state.stats).toBe(1)
})

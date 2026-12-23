import { expect, test } from 'claude-code/testing'
import type { Engine } from 'claude-code/testing'
import type { On, TurnCompleteReason } from 'claude-code'
import { CUSTOM_TITLE_RECORD, TEAMMATE_RECORD, isRenamable, searchArgs } from '../hooks/rename'

const RG = '/run/bin/rg'
const TRANSCRIPT = '/sessions/s.jsonl'

type World = { session: string; transcript?: string; records?: string; rg?: boolean }

const ran = (exitCode: number, stdout = '') => ({
  exitCode,
  stdout,
  stderr: '',
  isStdoutTruncated: false,
  isStderrTruncated: false,
})

const patternsOf = (argv: readonly string[]) => argv.flatMap((arg, i) => (argv[i - 1] === '-e' ? [arg] : []))

const world = (on: On, { session, transcript = TRANSCRIPT, records = '{"type":"user"}', rg = true }: World) => {
  const seen = { renames: 0, searches: [] as (readonly string[])[], renamed: undefined as Promise<void> | undefined }
  let renamed: () => void = () => undefined
  seen.renamed = new Promise<void>(resolve => (renamed = resolve))
  on('process.run', (_, e) => {
    if (e.argv[0] === '/usr/bin/env') return { value: ran(0, 'HOME=/Users/u\nPATH=/run/bin') }
    if (e.argv[0] !== RG) return { value: ran(1) }
    seen.searches.push(e.argv)
    const isMatched = patternsOf(e.argv).some(pattern => records.includes(pattern))
    return { value: isMatched ? ran(1) : ran(0, `${transcript}\n`) }
  })
  on('fs.stat', (_, e) =>
    rg && e.path === RG ? { value: { kind: 'file' as const, size: 1, mtimeMs: 0, isLink: false } } : { deny: 'no such file' },
  )
  on('session.id', () => ({ value: session }))
  on('session.info', () => ({ value: { transcriptPath: transcript } }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('tool.register', () => ({ value: { tool: 'registered' } }))
  on('command.register', () => ({ value: { command: 'registered' } }))
  on('ui.log', () => ({ value: undefined }))
  on('turn.complete', () => ({ text: '' }))
  on('command.run', { command: 'rename' }, () => {
    seen.renames += 1
    renamed()
    return {}
  })
  return seen
}

const started = ($: Engine, isInteractive: boolean) =>
  $.session.start({ cwd: '/work', surface: isInteractive ? 'terminal' : null, isInteractive })

const turnEnded = ($: Engine, reason: Exclude<TurnCompleteReason, 'refusal'> = 'answer', agentId?: string) =>
  $.turn.complete({
    answer: 'done',
    durationMs: 1,
    isAborted: reason === 'aborted',
    turnId: 't',
    reason,
    ...(agentId === undefined ? {} : { agentId }),
  })

test('an interactive session renames once after its first answered turn', async ($, on) => {
  const seen = world(on, { session: 'first-answer' })
  await started($, true)
  await turnEnded($)
  await seen.renamed
  expect(seen.renames).toBe(1)
  expect(seen.searches).toEqual([searchArgs(RG, TRANSCRIPT)])
})

test('a second answered turn does not rename again', async ($, on) => {
  const seen = world(on, { session: 'second-answer' })
  await started($, true)
  await turnEnded($)
  await seen.renamed
  await turnEnded($)
  expect(seen.renames).toBe(1)
  expect(seen.searches.length).toBe(1)
})

test('a transcript that already holds a custom title is never renamed', async ($, on) => {
  const seen = world(on, { session: 'titled', records: `{${CUSTOM_TITLE_RECORD},"customTitle":"x"}` })
  await started($, true)
  await turnEnded($)
  await turnEnded($)
  expect(seen.renames).toBe(0)
  expect(seen.searches.length).toBe(1)
})

test("a teammate pane's transcript is never renamed", async ($, on) => {
  const seen = world(on, { session: 'teammate', records: `{"type":"user",${TEAMMATE_RECORD}"session-1","agentName":"green"}` })
  await started($, true)
  await turnEnded($)
  await turnEnded($)
  expect(seen.renames).toBe(0)
  expect(seen.searches.length).toBe(1)
})

test('a non-interactive session never renames or searches', async ($, on) => {
  const seen = world(on, { session: 'headless' })
  await started($, false)
  await turnEnded($)
  expect(seen.renames).toBe(0)
  expect(seen.searches).toEqual([])
})

test("a subagent's answered turn never renames", async ($, on) => {
  const seen = world(on, { session: 'subagent' })
  await started($, true)
  await turnEnded($, 'answer', 'agent-1')
  expect(seen.renames).toBe(0)
  expect(seen.searches).toEqual([])
})

test('an aborted or errored first turn waits for the next answered turn', async ($, on) => {
  const seen = world(on, { session: 'aborted-first' })
  await started($, true)
  await turnEnded($, 'aborted')
  await turnEnded($, 'error')
  expect(seen.searches).toEqual([])
  await turnEnded($)
  await seen.renamed
  expect(seen.renames).toBe(1)
})

test('a session with no local transcript never renames', async ($, on) => {
  const seen = world(on, { session: 'no-transcript', transcript: '' })
  await started($, true)
  await turnEnded($)
  expect(seen.renames).toBe(0)
  expect(seen.searches).toEqual([])
})

test('a host without rg on PATH never renames', async ($, on) => {
  const seen = world(on, { session: 'no-rg', rg: false })
  await started($, true)
  await turnEnded($)
  expect(seen.renames).toBe(0)
})

test('only a search that lists the transcript itself counts as renamable', () => {
  expect(isRenamable({ exitCode: 0, stdout: `${TRANSCRIPT}\n` }, TRANSCRIPT)).toBe(true)
  expect(isRenamable({ exitCode: 1, stdout: '' }, TRANSCRIPT)).toBe(false)
  expect(isRenamable({ exitCode: 2, stdout: '' }, TRANSCRIPT)).toBe(false)
  expect(isRenamable({ exitCode: 0, stdout: '' }, TRANSCRIPT)).toBe(false)
  expect(isRenamable({ exitCode: 0, stdout: '/other.jsonl\n' }, TRANSCRIPT)).toBe(false)
})

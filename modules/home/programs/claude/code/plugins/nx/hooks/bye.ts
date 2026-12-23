import type { EngineInterface, Register } from 'claude-code'
import { passOn } from './hook-output'
import { binaryOf } from './host'

export const THANKS = '고마워 😘'

const BYE_DESCRIPTION = 'Thank Claude, compact, exit, and close this Rex pane'
const REX_TIMEOUT_MS = 3_000

type Stage = 'idle' | 'thanked' | 'leaving'
type RexBlock = { block_id?: unknown; window_id?: unknown } | null

let stage: Stage = 'idle'
let closeCommand: readonly string[] | undefined

const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error))

const blocksOf = (listing: string): RexBlock[] => {
  try {
    const blocks: unknown = JSON.parse(listing)?.blocks
    return Array.isArray(blocks) ? blocks : []
  } catch {
    return []
  }
}

export const closeArgs = (listing: string, me: string): readonly string[] | undefined => {
  const blocks = blocksOf(listing)
  const tab = blocks.find(block => block?.block_id === me)?.window_id
  if (typeof tab !== 'string') return undefined
  const isAloneInTab = blocks.every(block => block?.window_id !== tab || block?.block_id === me)
  return isAloneInTab ? ['window', 'close', tab] : ['block', 'close', me]
}

async function rexCloseCommand($: EngineInterface) {
  const me = await $.env.get('REX_BLOCK')
  const rex = me ? await binaryOf($, 'rex') : undefined
  if (!me || !rex) return undefined
  const listed = await $.process.run([rex, 'block', 'ls', '--json'], { timeoutMs: REX_TIMEOUT_MS })
  const args = listed.exitCode === 0 ? closeArgs(listed.stdout, me) : undefined
  return args && [rex, ...args]
}

function stay($: EngineInterface, error: unknown) {
  stage = 'idle'
  $.ui.log(`bye: the session stays open: ${errorText(error)}`)
}

async function leave($: EngineInterface) {
  const { skip } = await $.session.compact()
  if (skip !== undefined) throw new Error(skip)
  closeCommand = await rexCloseCommand($).catch(() => undefined)
  stage = 'leaving'
  void $.command.run({ command: 'exit' }).catch(error => stay($, error))
}

export async function startBye($: EngineInterface) {
  await $.command.register({ name: 'bye', description: BYE_DESCRIPTION, isTerminalOnly: true })
}

export const register: Register = on => {
  on('command.run', { command: 'bye' }, async $ => {
    stage = 'thanked'
    try {
      await $.prompt.submit({ text: THANKS, asUser: true, consent: 'Typed /bye' })
      return {}
    } catch (error) {
      stage = 'idle'
      return { text: `bye: ${errorText(error)}` }
    }
  })

  on('prompt.submit', ($, e, next) => {
    if (stage === 'thanked' && e.text !== THANKS) stage = 'idle'
    return next(e)
  }).catch(passOn)

  on('turn.complete', { reason: 'answer' }, async ($, e, next) => {
    const result = await next(e)
    if (e.agentId !== undefined || stage !== 'thanked') return result
    stage = 'idle'
    await leave($).catch(error => stay($, error))
    return result
  }).catch(passOn)

  on('turn.complete', { reason: ['aborted', 'refusal', 'error'] }, ($, e, next) => {
    if (e.agentId === undefined && stage === 'thanked') stage = 'idle'
    return next(e)
  }).catch(passOn)

  on('session.end', async ($, e, next) => {
    const ended = await next(e)
    if (stage === 'leaving' && closeCommand) {
      await $.process.run(closeCommand, { timeoutMs: REX_TIMEOUT_MS }).catch(() => undefined)
    }
    return ended
  }).catch(passOn)
}

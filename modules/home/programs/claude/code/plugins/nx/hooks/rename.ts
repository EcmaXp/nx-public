import type { EngineInterface, ProcessRunResult, Register, SessionStartInput } from 'claude-code'
import { passOn } from './hook-output'
import { binaryOf } from './host'

export const CUSTOM_TITLE_RECORD = '"type":"custom-title"'
export const TEAMMATE_RECORD = '"teamName":'
const SEARCH_TIMEOUT_MS = 3_000

let isInteractive = false
const attempted = new Set<string>()

const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error))

export const searchArgs = (rg: string, transcript: string) =>
  [rg, '--no-config', '--files-without-match', '--fixed-strings', '-e', CUSTOM_TITLE_RECORD, '-e', TEAMMATE_RECORD, transcript] as const

export const isRenamable = ({ exitCode, stdout }: Pick<ProcessRunResult, 'exitCode' | 'stdout'>, transcript: string) =>
  exitCode === 0 && stdout.trim() === transcript

export function startRename(e: SessionStartInput) {
  isInteractive = e.isInteractive
}

async function isTranscriptRenamable($: EngineInterface) {
  const { transcriptPath } = await $.session.info()
  const rg = transcriptPath ? await binaryOf($, 'rg') : undefined
  if (!rg) return false
  const searched = await $.process.run(searchArgs(rg, transcriptPath), { timeoutMs: SEARCH_TIMEOUT_MS })
  return isRenamable(searched, transcriptPath)
}

async function renameOnce($: EngineInterface) {
  const session = await $.session.id()
  if (attempted.has(session)) return
  attempted.add(session)
  if (!(await isTranscriptRenamable($))) return
  void $.command.run({ command: 'rename' }).catch(error => $.ui.log(`rename: ${errorText(error)}`))
}

export const register: Register = on => {
  on('turn.complete', { reason: 'answer' }, async ($, e, next) => {
    const result = await next(e)
    if (e.agentId === undefined && isInteractive) {
      await renameOnce($).catch(error => $.ui.log(`rename: ${errorText(error)}`))
    }
    return result
  }).catch(passOn)
}

import type { Register } from 'claude-code'
import { passOn } from './hook-output'

export const NUDGE_AFTER = 8
export const WINDOW_MS = 120_000
const MAX_TRACKED = 2_000
const MAX_SHAPE = 160

const QUOTED = /'[^']*'|"[^"]*"/g
const PATHLIKE = /(?:\$HOME|~|\/Users\/\S+|\/private\/\S+|\.\/|\.\.\/)?[\w.-]+(?:\/[\w.\-${}*]+)+/g
const BLOB = /[A-Za-z0-9+=]{32,}/g
const NUMBER = /\b[0-9a-f]{7,40}\b|\b\d+\b/g

type BashCall = { tool_input?: { command?: unknown }; session_id?: string; agent_id?: string }
type Context = { additionalContext?: string[] }

export const commandShape = (command: string) =>
  command
    .replace(QUOTED, 'S')
    .replace(PATHLIKE, 'P')
    .replace(BLOB, 'B')
    .replace(NUMBER, 'N')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, MAX_SHAPE)

export const nudgeText = (count: number, shape: string) =>
  [
    `repeat-nudge: ${count} Bash calls of the same shape in the last ${WINDOW_MS / 60_000} minutes (\`${shape}\`).`,
    'Each call, a Code Mode $ call included, pays the tool overhead again before the command starts.',
    "For the rest of this batch, run one process over every item: the tool's batch form, an in-process read, or a short script.",
    'To wait for something, use a blocking waiter instead of repeating a check.',
    'Details: ~/.agents/docs/guides/tool-calls.md',
  ].join(' ')

export function createRepeatWatch(now: () => number) {
  const seen = new Map<string, number[]>()
  const nudged = new Set<string>()
  return (scope: string, command: string): string | undefined => {
    const shape = commandShape(command)
    const key = `${scope}\n${shape}`
    if (!shape || nudged.has(key)) return undefined
    const at = now()
    const recent = [...(seen.get(key) ?? []).filter(earlier => at - earlier < WINDOW_MS), at]
    seen.delete(key)
    if (recent.length >= NUDGE_AFTER) {
      nudged.add(key)
      return nudgeText(recent.length, shape)
    }
    if (seen.size >= MAX_TRACKED) seen.delete(seen.keys().next().value as string)
    seen.set(key, recent)
    return undefined
  }
}

const watch = createRepeatWatch(Date.now)

export const register: Register = on => {
  on('classic.PostToolUse', { tool_name: ['Bash'] }, async <E, R extends Context>(_: unknown, e: E, next: (e: E) => Promise<R>) => {
    const result = await next(e)
    const { tool_input, session_id, agent_id } = e as BashCall
    const command = tool_input?.command
    if (typeof command !== 'string') return result
    const text = watch(`${session_id ?? ''}:${agent_id ?? ''}`, command)
    return text ? { ...result, additionalContext: [...(result.additionalContext ?? []), text] } : result
  }).catch(passOn)
}

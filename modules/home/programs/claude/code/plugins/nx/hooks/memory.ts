import type { EngineInterface, Register } from 'claude-code'
import { binaryOf } from './host'

const SEARCH = 'memory_search'
const SHOW = 'memory_show'
const KINDS = ['user', 'assistant', 'summary', 'report', 'step', 'commit', 'title', 'edit', 'read', 'error', 'task', 'paste', 'prompt']
const RUN_MS = 20_000
const INDEX_MS = 600_000

export type SearchInput = {
  query?: string
  file?: string
  project?: string
  since?: string
  kind?: string[]
  provider?: 'claude' | 'codex'
  session?: string
  events?: boolean
  limit?: number
  include_current?: boolean
}

export type ShowInput = { ref: string; window?: number; with_output?: boolean }

const SEARCH_SPEC = {
  name: SEARCH,
  description: [
    'Search every past Claude Code and Codex session on this machine (prompts, replies, compaction summaries, subagent reports, commits, edited files).',
    'Use it when the user points at earlier work ("last time", "the way we did X", "why did we pick Y") or before redoing or guessing something that may have been decided before.',
    'Pick rare words: names, paths, error text, commit subjects; try two or three variants (a synonym, the other language) before saying nothing was found.',
    'Each hit is one session: ref, date (UTC), kind, folder, title, and a snippet. Open a hit with memory_show. Cite the date and session when you use one.',
  ].join(' '),
  inputSchema: {
    type: 'object',
    properties: {
      query: { type: 'string', description: 'search words; leave empty with a filter (file, provider, project, since, session, kind) to list sessions newest first' },
      file: { type: 'string', description: 'only sessions that edited or read this path (suffix match)' },
      project: { type: 'string', description: 'only sessions whose working folder is this folder or below it' },
      since: { type: 'string', description: 'YYYY-MM-DD or Nd (days ago)' },
      kind: { type: 'array', items: { type: 'string', enum: KINDS } },
      provider: { type: 'string', enum: ['claude', 'codex'] },
      session: { type: 'string', description: 'only this session id prefix and its subagents' },
      events: { type: 'boolean', description: 'list single events instead of one hit per session' },
      limit: { type: 'integer', minimum: 1, maximum: 20 },
      include_current: { type: 'boolean', description: 'also search this session since its last compaction' },
    },
  },
  isDeferred: false,
} as const

const SHOW_SPEC = {
  name: SHOW,
  description:
    'Open a memory_search hit: the messages around a ref (<session>:<line>), or a whole session in compact form when ref is only a session id (there is no separate session argument). Tool output is left out unless with_output is set.',
  inputSchema: {
    type: 'object',
    properties: {
      ref: { type: 'string', description: '<session>:<line> from a hit, or a session id prefix' },
      window: { type: 'integer', minimum: 0, maximum: 20, description: 'messages before and after (default 3)' },
      with_output: { type: 'boolean' },
    },
    required: ['ref'],
  },
  isDeferred: false,
} as const

export function hasFilter(input: SearchInput): boolean {
  return Boolean(input.file || input.project || input.since || input.provider || input.session || input.kind?.length)
}

export function searchArgs(input: SearchInput, sessionId: string): string[] {
  const args = ['search']
  const flag = (name: string, value: string | number | undefined) => {
    if (value !== undefined && value !== '') args.push(`--${name}`, String(value))
  }
  flag('file', input.file)
  flag('project', input.project)
  flag('since', input.since)
  flag('provider', input.provider)
  flag('session', input.session)
  if (input.limit !== undefined) args.push('-k', String(input.limit))
  if (input.kind?.length) flag('kind', input.kind.join(','))
  if (input.events) args.push('--events')
  if (!input.include_current && sessionId) flag('exclude-session', sessionId)
  args.push('--', ...(input.query ?? '').split(/\s+/).filter(Boolean))
  return args
}

export function showArgs(input: ShowInput): string[] {
  const args = ['show']
  if (input.window !== undefined) args.push('--window', String(input.window))
  if (input.with_output) args.push('--with-output')
  args.push('--', input.ref)
  return args
}

async function run($: EngineInterface, args: string[]) {
  const bin = await binaryOf($, 'nxm')
  if (!bin) return { deny: 'nxm is not installed (not found on PATH)' }
  const out = await $.process.run([bin, ...args], { timeoutMs: RUN_MS }).catch((err: unknown) => ({
    exitCode: 1,
    stdout: '',
    stderr: String(err),
  }))
  if (out.exitCode !== 0) return { deny: (out.stderr || out.stdout).trim() || `nxm exited ${out.exitCode}` }
  return { result: out.stdout.trim() }
}

const failed = (err: unknown) => ({ deny: `nxm failed: ${String(err)}` })

async function indexInBackground($: EngineInterface) {
  const bin = await binaryOf($, 'nxm').catch(() => undefined)
  if (bin) await $.process.run([bin, 'index'], { timeoutMs: INDEX_MS }).catch(() => undefined)
}

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    await Promise.all([$.tool.register(SEARCH_SPEC), $.tool.register(SHOW_SPEC)])
    void indexInBackground($)
    return next(e)
  })

  on('tool.run', { tool: 'mcp__nx__memory_search' }, ($, e) => {
    const input = e as unknown as SearchInput
    if (!input.query?.trim() && !hasFilter(input)) return { deny: 'give query words, a filter, or both' }
    return $.session
      .id()
      .then(id => run($, searchArgs(input, id)))
      .catch(failed)
  })

  on('tool.run', { tool: 'mcp__nx__memory_show' }, ($, e) => run($, showArgs(e as unknown as ShowInput)).catch(failed))
}

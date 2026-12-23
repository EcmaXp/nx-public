import type { ToolGroupCall } from 'claude-code'

export const LINE_CHARS = 300
export const KEPT_SCRIPTS = 500

const OUTPUT_LINES = 10
const ERROR_LINES = 5

export type ReplEval = { text: string; isError: boolean }

export type ReplScript = { evalId: number; callId?: string; settledAt?: string; result?: ReplEval }

export type ReplScripts = ReadonlyArray<ReplScript>

export type ScriptEvent =
  | { kind: 'receipt'; evalId: number; callId: string }
  | { kind: 'settled'; evalId: number; settledAt: string; result: ReplEval }

export type RowView = { isLive: boolean; isExpanded: boolean }

export type ReplRow = {
  key: string
  code: string
  description: string
  dot: 'inactive' | 'error' | 'warning' | 'success'
  output: ReplEval | undefined
  isWaiting: boolean
}

type ReplOutput = { kind: 'receipt'; evalId: number } | { kind: 'eval'; eval: ReplEval } | { kind: 'stopped' }

type ReplRecord = {
  neverRan?: unknown
  stoppedBy?: unknown
  asyncDispatched?: unknown
  evalId?: unknown
  stdout?: string
  result?: unknown
  error?: string
}

type Block = { type: string; [field: string]: unknown }

const ANSI_SEQUENCE = /\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)?|[@-Z\\-_])/g
const CONTROL_CHARS = /[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/g
const MODEL_ADVICE = /^(Thrown at |The script (threw|was stopped) |\(\$ throws on a non-zero exit|Inner tool errors )/
const EVENT = /<event\b([^>]*)>([\s\S]*?)<\/event>/g
const RECEIPT = /^\(dispatched #(\d+)\)/
const NO_OUTPUT: ReplEval = { text: '', isError: false }
const STOPPED: ReplOutput = { kind: 'stopped' }

const nonEmpty = (value: unknown): string | undefined =>
  typeof value === 'string' && value.trim() !== '' ? value : undefined

export const replCode = (input: unknown): string | undefined =>
  nonEmpty((input as { code?: unknown } | null | undefined)?.code)

export const replDescription = (input: unknown): string =>
  nonEmpty((input as { description?: unknown } | null | undefined)?.description) ?? ''

const clipLine = (line: string): string => {
  if (line.length <= LINE_CHARS) return line
  const chars = Array.from(line)
  return chars.length <= LINE_CHARS ? line : `${chars.slice(0, LINE_CHARS).join('')}…`
}

export const plainText = (text: string): string =>
  text.replace(ANSI_SEQUENCE, '').replace(/\r\n?/g, '\n').replace(CONTROL_CHARS, '').trimEnd()

export const clipLines = (text: string, max = OUTPUT_LINES): string => {
  const lines = text.trimEnd().split('\n')
  const shown = lines.slice(0, max).map(clipLine)
  return (lines.length <= max ? shown : [...shown, `… +${lines.length - max} lines`]).join('\n')
}

export const errorMessage = (error: string): string => {
  const lines = error.split('\n')
  const advice = lines.findIndex(line => MODEL_ADVICE.test(line))
  return clipLines((advice > 0 ? lines.slice(0, advice) : lines).join('\n'), ERROR_LINES)
}

const formatResult = (result: unknown): string | undefined =>
  result === undefined ? undefined : typeof result === 'string' ? result : (JSON.stringify(result, null, 2) ?? String(result))

export const toEval = (parts: { logs?: string; result?: string; error?: string }): ReplEval | undefined => {
  const error = nonEmpty(parts.error)
  if (error !== undefined) return { text: plainText(error.trimStart()), isError: true }
  const text = plainText([parts.logs, parts.result].flatMap(part => nonEmpty(part)?.trimEnd() ?? []).join('\n'))
  return text === '' ? undefined : { text, isError: false }
}

export const compactEval = ({ text, isError }: ReplEval): ReplEval => ({
  text: isError ? errorMessage(text) : clipLines(text),
  isError,
})

export const parseOutput = (output: unknown): ReplOutput | undefined => {
  if (typeof output === 'string') {
    const error = toEval({ error: output })
    return error && { kind: 'eval', eval: error }
  }
  if (typeof output !== 'object' || output === null) return undefined
  const record: ReplRecord = output
  if (record.neverRan !== undefined || record.stoppedBy !== undefined) return STOPPED
  if (record.asyncDispatched === true && typeof record.evalId === 'number') {
    return { kind: 'receipt', evalId: record.evalId }
  }
  const parsed = toEval({ logs: record.stdout, result: formatResult(record.result), error: record.error })
  return parsed && { kind: 'eval', eval: parsed }
}

const unescape = (text: string): string => text.replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&')

const tagged = (body: string, tag: string): string | undefined => {
  const inner = body.match(new RegExp(`<${tag}>([\\s\\S]*?)</${tag}>`))?.[1]
  return inner === undefined ? undefined : unescape(inner)
}

const deliveryNonces = (text: string): string[] | undefined =>
  text
    .split('\n', 1)[0]
    ?.match(/nonces for this delivery:((?:[\s,]+[\w-]+)+)/)?.[1]
    ?.split(/[\s,]+/)
    .filter(nonce => nonce !== '')

const settles = (text: string, nonces?: ReadonlyArray<string>): ScriptEvent[] =>
  [...text.matchAll(EVENT)].flatMap(([, attrs = '', body = '']): ScriptEvent[] => {
    const attr = (name: string) => attrs.match(new RegExp(`\\b${name}="([^"]*)"`))?.[1]
    const evalId = Number(attr('eval'))
    if (attr('kind') !== 'repl-eval' || attr('status') !== 'settled' || !Number.isInteger(evalId)) return []
    if (nonces !== undefined && !nonces.includes(attr('nonce') ?? '')) return []
    const result = toEval({ logs: tagged(body, 'log'), result: tagged(body, 'result'), error: tagged(body, 'error') })
    return [{ kind: 'settled', evalId, settledAt: attr('at') ?? '', result: result ?? NO_OUTPUT }]
  })

export const queuedSettles = (text: string): ScriptEvent[] => (text.startsWith('<event ') ? settles(text) : [])

export const deliveredSettles = (text: string): ScriptEvent[] => {
  const nonces = deliveryNonces(text)
  return nonces === undefined ? [] : settles(text, nonces)
}

const blockText = (block: Block): string => {
  if (typeof block.text === 'string') return block.text
  if (typeof block.content === 'string') return block.content
  return Array.isArray(block.content) ? block.content.map(blockText).join('\n') : ''
}

const resultEvents = (tool: unknown, block: Block): ScriptEvent[] => {
  const callId = block.tool_use_id
  if (block.type !== 'tool_result' || typeof callId !== 'string') return []
  const text = blockText(block)
  if (tool === 'Poll') return deliveredSettles(text)
  const evalId = tool === 'REPL' ? text.match(RECEIPT)?.[1] : undefined
  return evalId === undefined ? [] : [{ kind: 'receipt', evalId: Number(evalId), callId }]
}

export const queueEvents = (blocks: ReadonlyArray<Block>): ScriptEvent[] =>
  blocks.flatMap(block => queuedSettles(blockText(block)))

export const toolResultEvents = (tool: unknown, blocks: ReadonlyArray<Block>): ScriptEvent[] =>
  blocks.flatMap(block => resultEvents(tool, block))

export const messageEvents = (messages: ReadonlyArray<{ content: ReadonlyArray<Block> }>): ScriptEvent[] => {
  const blocks = messages.flatMap(message => message.content)
  const tools = new Map(blocks.flatMap(block => (block.type === 'tool_use' ? [[block.id, block.name] as const] : [])))
  return blocks.flatMap(block => resultEvents(tools.get(block.tool_use_id), block))
}

const newest = (scripts: ReplScripts): ReplScripts =>
  scripts.length <= KEPT_SCRIPTS ? scripts : scripts.slice(-KEPT_SCRIPTS)

const applyEvent = (scripts: ReplScripts, event: ScriptEvent): ReplScripts => {
  if (event.kind === 'receipt') {
    if (scripts.some(script => script.callId === event.callId)) return scripts
    const unbound = scripts.findLastIndex(script => script.evalId === event.evalId && script.callId === undefined)
    const early = scripts[unbound]
    return early === undefined
      ? newest([...scripts, { evalId: event.evalId, callId: event.callId }])
      : scripts.with(unbound, { ...early, callId: event.callId })
  }
  const { evalId, settledAt, result } = event
  const last = scripts.findLastIndex(script => script.evalId === evalId)
  const held = scripts[last]
  if (held?.settledAt === settledAt) return scripts
  return held === undefined || held.result !== undefined
    ? newest([...scripts, { evalId, settledAt, result }])
    : scripts.with(last, { ...held, settledAt, result })
}

export const applyEvents = (scripts: ReplScripts, events: ReadonlyArray<ScriptEvent>): ReplScripts =>
  events.reduce(applyEvent, scripts)

export const mergeScripts = (replayed: ReplScripts, current: ReplScripts): ReplScripts => {
  const byCall = new Map<string, ReplScript>()
  for (const script of [...replayed, ...current]) {
    if (script.callId !== undefined) byCall.set(script.callId, { ...byCall.get(script.callId), ...script })
  }
  return newest([...byCall.values(), ...current.filter(script => script.callId === undefined)])
}

export const resultOf = (scripts: ReplScripts, callId: string | undefined): ReplEval | undefined =>
  callId === undefined ? undefined : scripts.findLast(script => script.callId === callId)?.result

export const callState = (
  call: Omit<ToolGroupCall, 'tool' | 'input'>,
  scripts: ReplScripts,
  { isLive, isExpanded }: RowView,
): Pick<ReplRow, 'dot' | 'output' | 'isWaiting'> => {
  const idle = { output: undefined, isWaiting: false }
  if (call.isRunning) return { ...idle, dot: 'inactive' }
  const parsed = call.isInterrupted ? STOPPED : parseOutput(call.output)
  if (parsed?.kind === 'stopped') return { ...idle, dot: 'warning' }
  const uncut = parsed?.kind === 'receipt' ? resultOf(scripts, call.tool_use_id) : parsed?.eval
  if (uncut === undefined) {
    if (call.isErrored) return { ...idle, dot: 'error' }
    if (parsed?.kind !== 'receipt') return { ...idle, dot: 'success' }
    const text = isLive ? `running in background (#${parsed.evalId})…` : `sent to background (#${parsed.evalId})`
    return { dot: 'inactive', output: { text, isError: false }, isWaiting: true }
  }
  const shown = isExpanded ? uncut : compactEval(uncut)
  const output = shown.text === '' ? undefined : shown
  if (call.isErrored || uncut.isError) return { ...idle, dot: 'error', output: uncut.isError ? output : undefined }
  return { ...idle, dot: 'success', output }
}

export const replRows = (calls: ReadonlyArray<ToolGroupCall>, scripts: ReplScripts, view: RowView): ReplRow[] =>
  calls.flatMap((call, i) => {
    const code = call.tool === 'REPL' ? replCode(call.input) : undefined
    if (code === undefined) return []
    return [
      {
        key: call.tool_use_id ?? `repl-${i}`,
        code,
        description: replDescription(call.input),
        ...callState(call, scripts, view),
      },
    ]
  })

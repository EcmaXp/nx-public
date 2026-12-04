import { atom, read, update } from 'claude-code'
import type { ElementTable, EngineInterface, Register, ToolGroupCall } from 'claude-code'

import { applyEvents, mergeScripts, messageEvents, queueEvents, replRows, toolResultEvents } from './repl-output'
import type { ReplRow, ReplScripts, RowView } from './repl-output'

const revision = atom({ plugin: 'nx', key: 'replRevision' } as const, 0)

let scripts: ReplScripts = []
let isCaughtUp = false
let catchingUp: Promise<void> | undefined

const codeRow = ({ Box, Code, Text }: ElementTable<'terminal'>, row: ReplRow) => (
  <Box key={row.key} flexDirection="column" marginTop={1}>
    <Text wrap="truncate-end">
      <Text color={row.dot}>⏺</Text> <Text bold>Code</Text>
      {row.description === '' ? '' : `(${row.description})`}
    </Text>
    <Box flexDirection="row">
      <Box flexShrink={0} width={5}>
        <Text dimColor>{'  ⎿  '}</Text>
      </Box>
      <Box flexDirection="column" flexGrow={1}>
        <Code source={row.code} language="javascript" />
        {row.output === undefined ? null : row.output.isError ? (
          <Text color="error">{row.output.text}</Text>
        ) : (
          <Text dimColor>{row.output.text}</Text>
        )}
      </Box>
    </Box>
  </Box>
)

const ignored = () => undefined

const passOn = <E, R>(_: EngineInterface, e: E, next: (e: E) => R) => next(e)

const keep = ($: EngineInterface, next: ReplScripts) => {
  if (next === scripts) return
  scripts = next
  void update($, revision, count => count + 1).catch(ignored)
}

const catchUp = ($: EngineInterface) =>
  (catchingUp ??= $.session
    .messages({ as: 'api' })
    .then(messages => {
      scripts = mergeScripts(applyEvents([], messageEvents(messages)), scripts)
    })
    .catch(ignored)
    .finally(() => {
      isCaughtUp = true
      catchingUp = undefined
    }))

const isWaiting = (row: ReplRow) => row.isWaiting

const drawn = async ($: EngineInterface, calls: ReadonlyArray<ToolGroupCall>, view: RowView) => {
  let rows = replRows(calls, scripts, view)
  if (!isCaughtUp && rows.some(isWaiting)) {
    await catchUp($)
    rows = replRows(calls, scripts, view)
  }
  if (!rows.some(isWaiting)) return rows
  await read($, revision)
  return replRows(calls, scripts, view)
}

export const register: Register = on => {
  on('classic.SessionStart', { source: 'resume' }, ($, e, next) => {
    isCaughtUp = false
    return next(e)
  }).catch(passOn)

  on('session.append', { door: 'queue', origin: { kind: 'engine' } }, ($, e, next) => {
    keep($, applyEvents(scripts, queueEvents(e.message.content)))
    return next(e)
  }).catch(passOn)

  on('session.append', { door: 'tool-result', origin: { tool: ['REPL', 'Poll'] } }, ($, e, next) => {
    keep($, applyEvents(scripts, toolResultEvents(e.origin.tool, e.message.content)))
    return next(e)
  }).catch(passOn)

  on('ui.render', { component: 'ToolUse', surface: 'terminal', props: { tool: 'REPL' } }, async ($, e, next) => {
    const [row] = await drawn($, [e.props], { isLive: false, isExpanded: e.props.isExpanded === true })
    return row === undefined ? next(e) : codeRow($.ui.resolve(e), row)
  })

  on('ui.render', { component: 'ToolResult', surface: 'terminal', props: { tool: 'REPL' } }, ($, e) => {
    const { Box } = $.ui.resolve(e)
    return <Box />
  })

  on(
    'ui.render',
    { component: 'ToolGroup', surface: 'terminal', props: { isExpanded: false, calls: { tool: 'REPL' } } },
    async ($, e, next) => {
      const rows = await drawn($, e.props.calls, { isLive: e.props.isActive, isExpanded: false })
      if (rows.length === 0) return next(e)
      const table = $.ui.resolve(e)
      const { Box } = table
      return (
        <Box flexDirection="column">
          {rows.map(row => codeRow(table, row))}
          {await next(e)}
        </Box>
      )
    },
  )
}

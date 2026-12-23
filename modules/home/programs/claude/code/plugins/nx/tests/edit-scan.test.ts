import { expect, test } from 'claude-code/testing'
import type { On } from 'claude-code'
import { withScanContext } from '../hooks/edit-scan'
import { parseHookOutput } from '../hooks/hook-output'

const SCANNER = '/run/bin/nx-edit-scan'
const SCAN_OUTPUT = '{"hookSpecificOutput":{"additionalContext":"Added 1"},"systemMessage":"edit-scan: +1"}'

const ran = (stdout: string) => ({
  exitCode: 0,
  stdout,
  stderr: '',
  isStdoutTruncated: false,
  isStderrTruncated: false,
})

const session = (on: On, scanOutput: string) => {
  const seen = { stdins: [] as string[], logs: [] as string[], events: [] as unknown[] }
  on('process.run', (_, e) => {
    if (e.argv[0] === '/usr/bin/env') return { value: ran('HOME=/Users/u\nPATH=/run/bin\n') }
    if (e.argv[0] !== SCANNER) return { value: ran('') }
    seen.stdins.push(e.init?.stdin ?? '')
    return { value: ran(scanOutput) }
  })
  on('fs.stat', (_, e) => {
    if (e.path !== SCANNER) return { deny: 'no such file' }
    const realPath = e.resolve ? SCANNER : undefined
    return { value: { kind: 'file' as const, size: 1, mtimeMs: 0, isLink: false, realPath } }
  })
  on('ui.log', (_, e) => {
    seen.logs.push(e.text)
    return { value: undefined }
  })
  on('http.fetch', () => ({ value: { status: 200, ok: true, headers: {}, text: '' } }))
  on('classic.PostToolUse', (_, e) => {
    seen.events.push(e)
    return { additionalContext: ['beneath'], updatedToolOutput: 'kept' }
  })
  return seen
}

test('edit-scan output keeps its context and its user-facing line', () => {
  const out = parseHookOutput({ exitCode: 0, stdout: SCAN_OUTPUT, stderr: '' })
  expect(out.additionalContext).toBe('Added 1')
  expect(out.systemMessage).toBe('edit-scan: +1')
})

test('the context of the scan is appended and nothing beneath is lost', () => {
  const beneath = { additionalContext: ['beneath'], updatedToolOutput: 'kept', block: 'held' }
  expect(withScanContext(beneath, { additionalContext: 'Added 1' })).toEqual({
    additionalContext: ['beneath', 'Added 1'],
    updatedToolOutput: 'kept',
    block: 'held',
  })
  const withoutContext: { block: string; additionalContext?: string[] } = { block: 'held' }
  expect(withScanContext(withoutContext, { additionalContext: 'Added 1' })).toEqual({
    block: 'held',
    additionalContext: ['Added 1'],
  })
})

test('a scan with no context hands the result beneath back as it is', () => {
  const beneath = { additionalContext: ['beneath'] }
  expect(withScanContext(beneath, {})).toBe(beneath)
})

test('a Write sends its whole PostToolUse payload to the scanner and gains its context', async ($, on) => {
  const seen = session(on, SCAN_OUTPUT)
  const result = await $.classic.PostToolUse({
    tool_name: 'Write',
    tool_input: { file_path: '/w/a.py', content: '# note\n' },
    tool_response: {},
    tool_use_id: 'u1',
  })
  expect(result).toEqual({ additionalContext: ['beneath', 'Added 1'], updatedToolOutput: 'kept' })
  expect(seen.logs).toEqual(['edit-scan: +1'])
  expect(seen.stdins.map(stdin => JSON.parse(stdin))).toEqual([
    expect.objectContaining({
      hook_event_name: 'PostToolUse',
      tool_name: 'Write',
      tool_input: { file_path: '/w/a.py', content: '# note\n' },
      tool_response: {},
      tool_use_id: 'u1',
    }),
  ])
})

test('Bash output reaches the next hook and is omitted from the scanner input', async ($, on) => {
  const seen = session(on, '')
  const call = {
    tool_name: 'Bash',
    tool_input: { command: 'ls' },
    tool_use_id: 'u1',
  }
  const tool_response = { stdout: 'a.py', stderr: '' }
  const result = await $.classic.PostToolUse({ ...call, tool_response })
  expect(result).toEqual({ additionalContext: ['beneath'], updatedToolOutput: 'kept' })
  expect(seen.events).toEqual([expect.objectContaining({ ...call, tool_response })])
  const inputs = seen.stdins.map(stdin => JSON.parse(stdin))
  expect(inputs).toEqual([expect.objectContaining(call)])
  expect(inputs[0]).not.toHaveProperty('tool_response')
  expect(seen.logs).toEqual([])
})

test('Edit and MultiEdit keep the original file and patch for the scanner', async ($, on) => {
  const seen = session(on, '')
  const tool_response = { originalFile: 'a\n', structuredPatch: [{ lines: ['-a', '+b'] }] }
  for (const tool_name of ['Edit', 'MultiEdit'])
    await $.classic.PostToolUse({ tool_name, tool_input: {}, tool_response, tool_use_id: 'u1' })
  expect(seen.stdins.map(stdin => JSON.parse(stdin).tool_response)).toEqual([tool_response, tool_response])
})

test('only Write, Edit, MultiEdit and Bash are scanned', async ($, on) => {
  const seen = session(on, SCAN_OUTPUT)
  for (const tool_name of ['Read', 'Glob', 'REPL', 'BashOutput'])
    await $.classic.PostToolUse({ tool_name, tool_input: {}, tool_response: {}, tool_use_id: 'u1' })
  expect(seen.stdins).toEqual([])
  for (const tool_name of ['Write', 'Edit', 'MultiEdit', 'Bash'])
    await $.classic.PostToolUse({ tool_name, tool_input: {}, tool_response: {}, tool_use_id: 'u1' })
  expect(seen.stdins.length).toBe(4)
})

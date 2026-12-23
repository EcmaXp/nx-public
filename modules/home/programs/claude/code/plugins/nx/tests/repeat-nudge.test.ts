import { expect, test } from 'claude-code/testing'
import type { On } from 'claude-code'
import { NUDGE_AFTER, WINDOW_MS, commandShape, createRepeatWatch } from '../hooks/repeat-nudge'

const show = (path: string) => `git -C '/Users/u/repo' show 'origin/main:${path}'`

const piped = (blob: string, wait: number) => `(echo ${blob} | base64 -d; sleep ${wait}) | pmon mcp data 2>&1`

const ran = (stdout: string) => ({ exitCode: 0, stdout, stderr: '', isStdoutTruncated: false, isStderrTruncated: false })

const quietWorld = (on: On) => {
  on('process.run', () => ({ value: ran('') }))
  on('fs.stat', () => ({ deny: 'no such file' }))
  on('ui.log', () => ({ value: undefined }))
  on('http.fetch', () => ({ value: { status: 200, ok: true, headers: {}, text: '' } }))
  on('classic.PostToolUse', () => ({ additionalContext: ['beneath'] }))
}

test('commands that differ only in quoted args, paths, numbers and hashes share a shape', () => {
  expect(commandShape(show('infra/a/main.tf'))).toBe(commandShape(show('infra/b/c/main.tf')))
  expect(commandShape('gh pr view 1379 -R acme/compliance')).toBe(commandShape('gh pr view 42 -R acme/app'))
  expect(commandShape('git status')).not.toBe(commandShape('git log -1'))
})

test('an encoded blob becomes a placeholder, so calls that differ only in it share a short shape', () => {
  const first = commandShape(piped('eyJqc29ucnBjIjoiMi4wIiwiaWQiOjB9'.repeat(8), 10))
  expect(first).toBe(commandShape(piped('eyJtZXRob2QiOiJ0b29scy9saXN0In0x'.repeat(6), 12)))
  expect(first).toBe('(echo B | base64 -d; sleep N) | pmon mcp data N>&N')
})

test('the nudge comes on the eighth same-shape call and only once per shape', () => {
  let now = 0
  const watch = createRepeatWatch(() => now)
  const answers = Array.from({ length: NUDGE_AFTER + 3 }, (_, i) => {
    now += 1_000
    return watch('s:', show(`root${i}/main.tf`))
  })
  expect(answers.slice(0, NUDGE_AFTER - 1).every(answer => answer === undefined)).toBe(true)
  expect(answers[NUDGE_AFTER - 1]).toContain('repeat-nudge: 8 Bash calls')
  expect(answers.slice(NUDGE_AFTER).every(answer => answer === undefined)).toBe(true)
})

test('calls spread wider than the window never nudge', () => {
  let now = 0
  const watch = createRepeatWatch(() => now)
  const step = WINDOW_MS / (NUDGE_AFTER - 2)
  const answers = Array.from({ length: NUDGE_AFTER * 3 }, (_, i) => {
    now += step
    return watch('s:', show(`root${i}/main.tf`))
  })
  expect(answers.every(answer => answer === undefined)).toBe(true)
})

test('each session and subagent counts on its own', () => {
  const watch = createRepeatWatch(() => 0)
  const answers = Array.from({ length: NUDGE_AFTER }, (_, i) => watch(`s:agent${i % 2}`, show(`r${i}`)))
  expect(answers.every(answer => answer === undefined)).toBe(true)
})

test('a Bash PostToolUse keeps the context beneath and adds the nudge on the eighth call', async ($, on) => {
  quietWorld(on)
  const results = []
  for (let i = 0; i < NUDGE_AFTER; i += 1)
    results.push(
      await $.classic.PostToolUse({
        tool_name: 'Bash',
        tool_input: { command: show(`root${i}/main.tf`) },
        tool_response: {},
        tool_use_id: `u${i}`,
        session_id: 'repeat-nudge-integration',
      }),
    )
  expect(results[0]).toEqual({ additionalContext: ['beneath'] })
  const last = results[NUDGE_AFTER - 1] as { additionalContext: string[] }
  expect(last.additionalContext[0]).toBe('beneath')
  expect(last.additionalContext.some(text => text.startsWith('repeat-nudge: 8 Bash calls'))).toBe(true)
})

import { expect, test } from 'claude-code/testing'
import { createModes } from '../hooks/modes'

test('a loop whose mode was never seen reads as plan, the strictest mode', () => {
  const modes = createModes()
  expect(modes.of()).toBe('plan')
  expect(modes.of('a1')).toBe('plan')
})

test('the last mode seen on the main loop is the mode of the main loop', () => {
  const modes = createModes()
  modes.see({ permission_mode: 'default' })
  modes.see({ permission_mode: 'acceptEdits' })
  expect(modes.of()).toBe('acceptEdits')
})

test('an event without a mode changes nothing', () => {
  const modes = createModes()
  modes.see({ permission_mode: 'auto' })
  modes.see({})
  modes.see({ permission_mode: '' })
  expect(modes.of()).toBe('auto')
})

test('each subagent keeps its own mode, apart from the main loop and from the others', () => {
  const modes = createModes()
  modes.see({ permission_mode: 'auto' })
  modes.see({ permission_mode: 'default', agent_id: 'a1' })
  modes.see({ permission_mode: 'bypassPermissions', agent_id: 'a2' })
  expect([modes.of(), modes.of('a1'), modes.of('a2')]).toEqual(['auto', 'default', 'bypassPermissions'])
})

test('a subagent never inherits the mode of the main loop', () => {
  const modes = createModes()
  modes.see({ permission_mode: 'bypassPermissions' })
  expect(modes.of('unseen')).toBe('plan')
})

import { expect, test } from 'claude-code/testing'
import { hasFilter, searchArgs, showArgs } from '../hooks/memory'

test('search leaves out the current session unless asked and passes words after --', () => {
  expect(searchArgs({ query: 'cache  ttl' }, 'abc')).toEqual(['search', '--exclude-session', 'abc', '--', 'cache', 'ttl'])
  expect(searchArgs({ query: 'x', include_current: true }, 'abc')).toEqual(['search', '--', 'x'])
})

test('search maps every filter to its CLI flag', () => {
  expect(
    searchArgs(
      {
        query: '-n flag',
        file: 'a/b.rs',
        project: '~/nx',
        since: '7d',
        provider: 'codex',
        session: '1f20',
        limit: 3,
        kind: ['user', 'commit'],
        events: true,
      },
      '',
    ),
  ).toEqual([
    'search',
    '--file',
    'a/b.rs',
    '--project',
    '~/nx',
    '--since',
    '7d',
    '--provider',
    'codex',
    '--session',
    '1f20',
    '-k',
    '3',
    '--kind',
    'user,commit',
    '--events',
    '--',
    '-n',
    'flag',
  ])
})

test('show passes only the options given, then the ref after --', () => {
  expect(showArgs({ ref: '1f20edfe:12' })).toEqual(['show', '--', '1f20edfe:12'])
  expect(showArgs({ ref: '1f20edfe', window: 0, with_output: true })).toEqual(['show', '--window', '0', '--with-output', '--', '1f20edfe'])
  expect(showArgs({ ref: '--db' })).toEqual(['show', '--', '--db'])
})

test('a filter alone is enough to list sessions, and an empty kind list is not a filter', () => {
  expect(hasFilter({ provider: 'codex' })).toBe(true)
  expect(hasFilter({ since: '7d' })).toBe(true)
  expect(hasFilter({ kind: [] })).toBe(false)
  expect(hasFilter({ query: 'x' })).toBe(false)
  expect(searchArgs({ provider: 'codex' }, '')).toEqual(['search', '--provider', 'codex', '--'])
})

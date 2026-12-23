import { expect, test } from 'claude-code/testing'
import { closeArgs } from '../hooks/bye'

const ME = 'block:me'
const listing = (...blocks: [string, string][]) =>
  JSON.stringify({ blocks: blocks.map(([block_id, window_id]) => ({ block_id, window_id })) })

test('a pane alone in its tab closes the tab', () => {
  expect(closeArgs(listing([ME, 'window:mine'], ['block:other', 'window:other']), ME)).toEqual(['window', 'close', 'window:mine'])
})

test('a pane in a split tab closes only itself', () => {
  expect(closeArgs(listing([ME, 'window:mine'], ['block:server', 'window:mine']), ME)).toEqual(['block', 'close', ME])
})

test('a pane that Rex does not list closes nothing', () => {
  expect(closeArgs(listing(['block:other', 'window:other']), ME)).toBeUndefined()
})

test('a listing that is not the expected JSON closes nothing', () => {
  expect(closeArgs('Error: no server', ME)).toBeUndefined()
  expect(closeArgs('{"blocks":[null,{"block_id":"block:me"}]}', ME)).toBeUndefined()
})

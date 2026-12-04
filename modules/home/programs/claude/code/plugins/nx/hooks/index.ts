import type { Register } from 'claude-code'
import { register as bashSafe } from './bash-safe'
import { register as commentScan } from './comment-scan'
import { register as memory } from './memory'
import { register as replCode } from './repl-code'
import { register as roster } from './roster'
import { register as telemetry } from './telemetry'

export const register: Register = (on, options) => {
  bashSafe(on, options)
  memory(on, options)
  replCode(on, options)
  roster(on, options)
  telemetry(on, options)
  commentScan(on, options)
}

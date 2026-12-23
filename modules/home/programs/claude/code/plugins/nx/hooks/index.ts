import type { Register } from 'claude-code'
import { register as bashSafe } from './bash-safe'
import { register as bye, startBye } from './bye'
import { register as editScan } from './edit-scan'
import { register as memory, startMemory } from './memory'
import { register as rename, startRename } from './rename'
import { register as repeatNudge } from './repeat-nudge'
import { register as replCode } from './repl-code'
import { register as roster } from './roster'
import { register as telemetry } from './telemetry'

export const register: Register = (on, options) => {
  bashSafe(on, options)
  memory(on, options)
  replCode(on, options)
  roster(on, options)
  telemetry(on, options)
  editScan(on, options)
  repeatNudge(on, options)
  bye(on, options)
  rename(on, options)

  on('session.start', async ($, e, next) => {
    startRename(e)
    await Promise.all([startMemory($), startBye($).catch(() => undefined)])
    return next(e)
  })
}

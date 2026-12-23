const MAIN_LOOP = ''
const STRICTEST_MODE = 'plan'

type Seen = { permission_mode?: string; agent_id?: string }

export function createModes() {
  const lastSeen = new Map<string, string>()
  return {
    see: ({ permission_mode, agent_id }: Seen) => {
      if (permission_mode) lastSeen.set(agent_id ?? MAIN_LOOP, permission_mode)
    },
    of: (loop?: string) => lastSeen.get(loop ?? MAIN_LOOP) ?? STRICTEST_MODE,
  }
}

const modes = createModes()

export const seeMode = modes.see
export const modeOf = modes.of

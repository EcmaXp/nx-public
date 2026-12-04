export type ReplRevision = number

declare module 'claude-code' {
  interface PluginState {
    nx: { replRevision: ReplRevision }
  }
}

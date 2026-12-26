import type { ToolBundle, ToolsStatus } from '@/lib/bindings'

/** The tool bundle a harness's Install fetches (the first-use one), if any */
export function bundleForHarness(harnessId: string): ToolBundle | null {
  return harnessId === 'claude-code' ? 'claudeCode' : null
}

/** Runtimes with a CLI we can't install into the sandbox yet */
export function installUnsupported(harnessId: string): boolean {
  return harnessId === 'gemini-cli'
}

export type InstallState =
  'unknown' | 'idle' | 'installing' | 'failed' | 'installed'

/** What the Install row shows for a bundle's status */
export function installState(
  status: ToolsStatus | undefined,
  starting: boolean
): InstallState {
  if (!status) return 'unknown'
  if (status.installing || starting) return 'installing'
  if (status.error) return 'failed'
  return status.ready ? 'installed' : 'idle'
}

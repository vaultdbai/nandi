/**
 * Found in Claude Code: which found servers to list and how to name where
 * each came from. Added ones show in the connectors list instead. Pure.
 */

import type { FoundServerInfo, ImportOrigin } from '@/lib/bindings'

/**
 * Servers still to review, then those that need this computer. `added`:
 * the found keys the installed connectors came from (newer than the list)
 */
export function foundToShow(
  servers: FoundServerInfo[],
  added: string[] = []
): FoundServerInfo[] {
  const rank = (server: FoundServerInfo) =>
    server.status.kind === 'needsReview' ? 0 : 1
  return servers
    .filter(
      server => server.status.kind !== 'added' && !added.includes(server.key)
    )
    .sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name))
}

/** The locale key naming the settings file a server was found in */
export function originLabel(origin: ImportOrigin): string {
  switch (origin.kind) {
    case 'claudeCode':
      return 'foundServers.fromClaudeCode'
    case 'claudeCodeProject':
      return 'foundServers.fromProject'
    case 'mcpJson':
      return 'foundServers.fromMcpJson'
    case 'claudeDesktop':
      return 'foundServers.fromDesktop'
  }
}

/**
 * Library › Installed: an installed or added MCP server's status, tools
 * and the agents granted it. Pure.
 */

import type { GrantInfo } from '@/lib/bindings'
import type { ConnectorDetails } from '@/hooks/useConnectors'

export type ServerStatus = 'ready' | 'needsSignIn' | 'failing'

/** An HTTP server's answer that means "sign in first" (as `any_mcp.rs`) */
export function saysSignIn(error: string): boolean {
  const lower = error.toLowerCase()
  return [
    'authorization required',
    '401',
    'unauthorized',
    'not signed in',
  ].some(words => lower.includes(words))
}

export function serverStatus(connector: ConnectorDetails): ServerStatus {
  if (connector.package?.signedIn === false) return 'needsSignIn'
  const error = connector.status.error
  if (error) return saysSignIn(error) ? 'needsSignIn' : 'failing'
  return 'ready'
}

/** Tools that only read, and tools that ask on each call */
export function toolCounts(connector: ConnectorDetails): {
  read: number
  write: number
} {
  const tools = connector.package?.tools ?? []
  const read = tools.filter(tool => tool.access === 'read').length
  return { read, write: tools.length - read }
}

/** The agents granted the connector, read or write, without repeats */
export function grantedAgents(grants: GrantInfo[], id: string): string[] {
  return [
    ...new Set(
      grants.filter(grant => grant.connector === id).map(grant => grant.agent)
    ),
  ].sort()
}

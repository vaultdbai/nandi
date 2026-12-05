import { describe, expect, it } from 'vitest'
import type { GrantInfo } from '@/lib/bindings'
import type { ConnectorDetails } from '@/hooks/useConnectors'
import {
  grantedAgents,
  saysSignIn,
  serverStatus,
  toolCounts,
} from './server-status-model'

const connector = (
  error: string | null,
  signedIn: boolean | null,
  tools: ('read' | 'write')[] = []
) =>
  ({
    id: 'tickets',
    status: { installed: true, running: false, healthy: false, error },
    package: {
      signedIn,
      tools: tools.map((access, i) => ({
        name: `t${i}`,
        description: 'd',
        access,
      })),
    },
  }) as unknown as ConnectorDetails

describe('server-status-model', () => {
  it('says ready, needs sign-in or failing', () => {
    expect(serverStatus(connector(null, null))).toBe('ready')
    expect(serverStatus(connector(null, true))).toBe('ready')
    expect(serverStatus(connector(null, false))).toBe('needsSignIn')
    expect(
      serverStatus(connector('authorization required: Bearer', null))
    ).toBe('needsSignIn')
    expect(serverStatus(connector('Docker is not running', null))).toBe(
      'failing'
    )
    expect(saysSignIn('HTTP 401')).toBe(true)
  })

  it('counts read and ask-each-call tools', () => {
    expect(
      toolCounts(connector(null, null, ['read', 'write', 'write']))
    ).toEqual({ read: 1, write: 2 })
  })

  it('lists the agents granted, once each', () => {
    const grant = (agent: string, connectorId: string) =>
      ({ agent, connector: connectorId, access: 'read' }) as GrantInfo
    expect(
      grantedAgents(
        [
          grant('nandi', 'tickets'),
          grant('triager', 'tickets'),
          grant('nandi', 'tickets'),
          grant('x', 'other'),
        ],
        'tickets'
      )
    ).toEqual(['nandi', 'triager'])
  })
})

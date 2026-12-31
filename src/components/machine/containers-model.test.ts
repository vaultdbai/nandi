import { describe, expect, it } from 'vitest'
import type { ContainerRow } from '@/lib/bindings'
import {
  describeContainer,
  hasStoppableIdle,
  runningForMs,
  canStop,
} from './containers-model'

function row(overrides: Partial<ContainerRow>): ContainerRow {
  return {
    id: 'c1',
    name: 'nandi-agent-x-writer',
    kind: 'sandbox',
    agentId: 'writer',
    agentName: 'Writer',
    protected: false,
    port: null,
    pilot: null,
    startedAt: 1000,
    idleForSecs: null,
    ...overrides,
  }
}

describe('containers-model', () => {
  it('names each kind in plain words with its agent and port', () => {
    expect(describeContainer(row({}))).toEqual({
      key: 'machine.containers.kind.sandbox',
      params: { agent: 'Writer', port: '', name: 'nandi-agent-x-writer' },
    })
    const port = describeContainer(row({ kind: 'port', port: 3000 }))
    expect(port.key).toBe('machine.containers.kind.port')
    expect(port.params.port).toBe(3000)
    const relay = describeContainer(
      row({ kind: 'networkRelay', agentId: null, name: 'nandi-egress' })
    )
    expect(relay.key).toBe('machine.containers.kind.networkRelay')
  })

  it('measures how long it has run, never below zero', () => {
    expect(runningForMs(row({ startedAt: 1000 }), 61_000)).toBe(60_000)
    expect(runningForMs(row({ startedAt: 1000 }), 0)).toBe(0)
  })

  it('gives the relay and the gateway no Stop', () => {
    expect(canStop(row({ kind: 'networkRelay', protected: true }))).toBe(false)
    expect(canStop(row({ kind: 'gateway', protected: true }))).toBe(false)
    expect(canStop(row({ kind: 'sandbox' }))).toBe(true)
  })

  it('offers Stop idle only when a sandbox or browser is listed', () => {
    expect(hasStoppableIdle([])).toBe(false)
    expect(hasStoppableIdle([row({ kind: 'port' })])).toBe(false)
    expect(hasStoppableIdle([row({ kind: 'browser' })])).toBe(true)
  })
})

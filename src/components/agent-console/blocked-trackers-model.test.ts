import { describe, expect, it } from 'vitest'
import type { RunEventRecord } from '@/lib/bindings'
import {
  blockedTrackers,
  TRACKER_ALLOWED,
  TRACKERS_BLOCKED,
} from './blocked-trackers-model'

const event = (id: number, kind: string, payload: unknown): RunEventRecord =>
  ({ id, runId: 'r1', kind, payload, createdAt: id }) as RunEventRecord

describe('blockedTrackers', () => {
  it('lists each blocked host once, in order', () => {
    const events = [
      event(1, 'agent://tool_call', { tool: 'x' }),
      event(2, TRACKERS_BLOCKED, { hosts: ['ad.doubleclick.net', 'a.b.com'] }),
      event(3, TRACKERS_BLOCKED, { hosts: ['a.b.com', 'c.d.com'] }),
    ]
    expect(blockedTrackers(events)).toEqual([
      { host: 'ad.doubleclick.net', allowed: null },
      { host: 'a.b.com', allowed: null },
      { host: 'c.d.com', allowed: null },
    ])
  })

  it('marks what the person allowed, and Always stays Always', () => {
    const events = [
      event(1, TRACKERS_BLOCKED, { hosts: ['a.b.com', 'c.d.com'] }),
      event(2, TRACKER_ALLOWED, { host: 'a.b.com', always: false }),
      event(3, TRACKER_ALLOWED, { host: 'c.d.com', always: true }),
      event(4, TRACKER_ALLOWED, { host: 'c.d.com', always: false }),
    ]
    expect(blockedTrackers(events)).toEqual([
      { host: 'a.b.com', allowed: 'once' },
      { host: 'c.d.com', allowed: 'always' },
    ])
  })

  it('skips payloads it cannot read', () => {
    const events = [
      event(1, TRACKERS_BLOCKED, null),
      event(2, TRACKERS_BLOCKED, { hosts: 'a.b.com' }),
      event(3, TRACKERS_BLOCKED, { hosts: [7, 'ok.com'] }),
    ]
    expect(blockedTrackers(events)).toEqual([{ host: 'ok.com', allowed: null }])
  })
})

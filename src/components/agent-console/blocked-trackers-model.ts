/**
 * Pure derivations for a run's "trackers blocked" line: which hosts the
 * browser refused as trackers, and what the person allowed since. Read
 * from the run's record (`agent://trackers_blocked`,
 * `agent://tracker_allowed`). No React, no I/O.
 */
import type { RunEventRecord } from '@/lib/bindings'

export const TRACKERS_BLOCKED = 'agent://trackers_blocked'
export const TRACKER_ALLOWED = 'agent://tracker_allowed'

export type TrackerAllowance = 'once' | 'always' | null

export interface BlockedTracker {
  host: string
  allowed: TrackerAllowance
}

function record(payload: unknown): Record<string, unknown> {
  return payload !== null && typeof payload === 'object'
    ? (payload as Record<string, unknown>)
    : {}
}

/** Each host blocked in the run, once, in the order first blocked */
export function blockedTrackers(events: RunEventRecord[]): BlockedTracker[] {
  const found = new Map<string, TrackerAllowance>()
  for (const event of events) {
    const payload = record(event.payload)
    if (event.kind === TRACKERS_BLOCKED && Array.isArray(payload.hosts)) {
      for (const host of payload.hosts) {
        if (typeof host === 'string' && !found.has(host)) found.set(host, null)
      }
    } else if (
      event.kind === TRACKER_ALLOWED &&
      typeof payload.host === 'string'
    ) {
      const always = payload.always === true
      if (always || found.get(payload.host) !== 'always') {
        found.set(payload.host, always ? 'always' : 'once')
      }
    }
  }
  return [...found].map(([host, allowed]) => ({ host, allowed }))
}

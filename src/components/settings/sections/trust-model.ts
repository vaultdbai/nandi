/**
 * Settings › Trust: the pure rules the view follows.
 */
import type { TrustOverview } from '@/lib/bindings'

/** Whether nothing is trusted: no standing yes of any kind */
export function isTrustEmpty(trust: TrustOverview): boolean {
  return (
    trust.phones.length === 0 &&
    trust.signIns.length === 0 &&
    trust.autoApprove.length === 0 &&
    trust.connectorAccess.length === 0 &&
    trust.keys.length === 0 &&
    trust.trackers.length === 0 &&
    trust.pilots.length === 0 &&
    trust.browserProfiles.length === 0 &&
    trust.automations.length === 0
  )
}

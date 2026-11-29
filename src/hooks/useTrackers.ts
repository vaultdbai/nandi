/**
 * Trackers the browser refused without asking: the person's Allow on a
 * run's "trackers blocked" line. Removing an Always is in Settings › Trust
 * (`useStandingTrust`).
 */
import { client } from '@/lib/client'
import { useClientMutation } from '@/hooks/useClientQuery'

/** Allow once (this run only) or Always (a grant for the agent) */
export function useAllowBlockedTracker() {
  return useClientMutation(
    (input: {
      agentId: string
      runId: string
      host: string
      always: boolean
    }) =>
      client.allowBlockedTracker(
        input.agentId,
        input.runId,
        input.host,
        input.always
      ),
    { invalidates: ['runDetail'] }
  )
}

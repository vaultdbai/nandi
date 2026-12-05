import { client } from '@/lib/client'
import { useClientMutation, useClientQuery } from '@/hooks/useClientQuery'
import type { ReplayRequest } from '@/lib/bindings'

/**
 * Running a finished run again from one of its steps (`run_replay`), and
 * the links between a run and its replays.
 */
export const replayQueryKeys = {
  all: ['runReplayLinks'] as const,
  links: (runId: string) => ['runReplayLinks', runId] as const,
}

/** The run this one replays, and the runs that replay it */
export function useReplayLinks(runId: string) {
  return useClientQuery(replayQueryKeys.links(runId), () =>
    client.getReplayLinks(runId)
  )
}

/** Starts a replay; resolves to the new run's ID */
export function useReplayRun() {
  return useClientMutation(
    (request: ReplayRequest) => client.replayRun(request),
    { invalidates: replayQueryKeys.all }
  )
}

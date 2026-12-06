/**
 * Pure rules for "Run again from here" (`run_replay` in the core): which
 * runs can be replayed, which steps offer it, and the request it sends.
 */
import type { ReplayRequest, RunSummary } from '@/lib/bindings'
import { STUDIO_AGENT_ID } from '@/lib/agent-identity'
import type { TimelineStep } from './run-detail-model'

const REPLAYABLE: readonly RunSummary['status'][] = [
  'completed',
  'failed',
  'cancelled',
]

/**
 * A finished run of an agent (not Ask's), that doesn't continue a
 * compacted run. The core checks again (and refuses harness agents).
 */
export function canReplay(run: RunSummary): boolean {
  return (
    REPLAYABLE.includes(run.status) &&
    run.agentId !== STUDIO_AGENT_ID &&
    !run.parentRunId
  )
}

/** Each of the agent's steps (its replies), by message ID: 1 for the first */
export function stepNumbers(steps: TimelineStep[]): Map<string, number> {
  const numbers = new Map<string, number>()
  for (const step of steps) {
    if (step.kind === 'reply') numbers.set(step.id, numbers.size + 1)
  }
  return numbers
}

/** The request, with blank fields left out */
export function replayRequest(
  runId: string,
  fromMessageId: string,
  instruction: string,
  model: string
): ReplayRequest {
  return {
    runId,
    fromMessageId,
    instruction: instruction.trim() || null,
    model: model.trim() || null,
  }
}

/** Run IDs are UUIDs; links show the first block */
export function shortRunId(id: string): string {
  return id.length > 12 ? id.slice(0, 8) : id
}

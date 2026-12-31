/**
 * The receipt under a finished run in a live chat, as data: how it ended,
 * the files its folder holds, the approvals decided in it, and the
 * Request a `work_start` call opened. Pure; `RunReceipt` and `RequestCard`
 * render it.
 */
import type { ChatMessage, RunDetail, RunStatus } from '@/lib/bindings'

/** Statuses a receipt is for: the run is over (a compacted one carries on) */
export type ReceiptStatus = Extract<
  RunStatus,
  'completed' | 'failed' | 'cancelled'
>

export interface RunReceiptData {
  status: ReceiptStatus
  /** Names inside the run's own folder */
  files: string[]
  /** Approvals decided in the run (pending and expired ones don't count) */
  approvals: number
  /** Anything beyond "it finished fine": a bad end, files or decisions */
  notable: boolean
}

const isReceiptStatus = (status: RunStatus): status is ReceiptStatus =>
  status === 'completed' || status === 'failed' || status === 'cancelled'

/**
 * The messages a receipt follows: the last of each run, by message ID, to
 * the run's ID. A run's own messages may be interleaved with others'.
 */
export function receiptAnchors(
  messages: readonly ChatMessage[]
): Map<string, string> {
  const lastOfRun = new Map<string, string>()
  for (const message of messages) {
    if (message.runId !== null) lastOfRun.set(message.runId, message.id)
  }
  const anchors = new Map<string, string>()
  for (const [runId, messageId] of lastOfRun) anchors.set(messageId, runId)
  return anchors
}

/** The receipt of a run, or null while it is still going (or compacted) */
export function buildReceipt(
  detail: Pick<RunDetail, 'run' | 'messages'>,
  files: readonly string[]
): RunReceiptData | null {
  const status = detail.run.status
  if (!isReceiptStatus(status)) return null
  const approvals = detail.messages.filter(
    m =>
      m.kind === 'approval' &&
      (m.status === 'approved' || m.status === 'rejected')
  ).length
  return {
    status,
    files: [...files],
    approvals,
    notable: status !== 'completed' || files.length > 0 || approvals > 0,
  }
}

/** The Request a successful `work_start` call opened, if its result says */
export function workStartRequestId(message: ChatMessage): string | null {
  if (
    message.kind !== 'toolCall' ||
    message.tool !== 'work_start' ||
    message.status !== 'done' ||
    message.isError ||
    !message.result
  ) {
    return null
  }
  try {
    const parsed: unknown = JSON.parse(message.result)
    const id =
      typeof parsed === 'object' && parsed !== null
        ? (parsed as Record<string, unknown>).request_id
        : null
    return typeof id === 'string' && id !== '' ? id : null
  } catch {
    return null
  }
}

/** Runs with an error message in the list: shown without any lookup */
export function failedRuns(messages: readonly ChatMessage[]): Set<string> {
  const failed = new Set<string>()
  for (const message of messages) {
    if (message.kind === 'error' && message.runId !== null) {
      failed.add(message.runId)
    }
  }
  return failed
}

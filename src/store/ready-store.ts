import { create } from 'zustand'
import { devtools } from 'zustand/middleware'
import {
  initialItems,
  jobOutcome,
  retryItem,
  settle,
  startable,
  withState,
  type ReadyItem,
  type ReadyItemId,
} from '@/components/onboarding/ready-model'
import type { SandboxImage } from '@/lib/bindings'
import { client } from '@/lib/client'
import { plainError } from '@/lib/toast-error'

/** How often a running download is asked how it is going */
const POLL_MS = 2000

/** Words for Docker not being ready; the step shows its own text */
export const DOCKER_NOT_READY = 'docker-not-ready'

/** A status read failed with no words of its own; the step shows its text */
export const STATUS_UNREADABLE = 'status-unreadable'

/** Bumped when setup starts again, so a finish from the last round is ignored */
let generation = 0

/** The failed outcome for a status read that returned `error` */
function unreadable(error: unknown): Outcome {
  return {
    state: 'failed',
    error: (error ? plainError(error) : '') || STATUS_UNREADABLE,
  }
}

interface ReadyState {
  items: ReadyItem[]
  /** `start` ran once; later calls do nothing (use `retry`) */
  started: boolean
  /**
   * Starts every item that can run now, and keeps going as each finishes.
   * Setup calls it as it leaves the registries step (or opens on a later
   * one), so the downloads run while the person does the rest. Once only:
   * a failed item runs again through `retry`.
   */
  start: () => void
  /** Retry one item (its dependants follow) */
  retry: (id: ReadyItemId) => void
  /** Back to the start, for setup run again (a job still going is ignored) */
  reset: () => void
}

type Outcome =
  { state: 'done' | 'skipped' } | { state: 'failed'; error: string }

const sleep = (ms: number) =>
  new Promise<void>(resolve => setTimeout(resolve, ms))

async function runDocker(): Promise<Outcome> {
  const report = await client.checkMachine(true)
  if (report.status === 'error')
    return { state: 'failed', error: plainError(report.error) }
  return report.data.dockerReady
    ? { state: 'done' }
    : { state: 'failed', error: DOCKER_NOT_READY }
}

async function runImage(image: SandboxImage): Promise<Outcome> {
  const read = async () => client.getImageStatus(image)
  const firstRead = await read()
  if (firstRead.status === 'error') return unreadable(firstRead.error)
  const first = firstRead.data
  if (first.present && first.current) return { state: 'done' }
  // A pull the core already started (a run needed it) is joined, not doubled
  if (!first.pulling && !first.building) {
    const started = await client.pullImage(image)
    if (started.status === 'error')
      return { state: 'failed', error: plainError(started.error) }
  }
  for (;;) {
    await sleep(POLL_MS)
    const statusRead = await read()
    if (statusRead.status === 'error') return unreadable(statusRead.error)
    const status = statusRead.data
    const outcome = jobOutcome({
      working: status.pulling || status.building,
      ready: status.present && status.current,
      error: status.error,
    })
    if (outcome) return outcome
  }
}

async function runTools(): Promise<Outcome> {
  const read = async () => client.getToolsStatus('claudeCode')
  const firstRead = await read()
  if (firstRead.status === 'error') return unreadable(firstRead.error)
  const first = firstRead.data
  if (first.ready) return { state: 'done' }
  if (!first.installing) {
    const started = await client.installTools('claudeCode')
    if (started.status === 'error')
      return { state: 'failed', error: plainError(started.error) }
  }
  for (;;) {
    await sleep(POLL_MS)
    const statusRead = await read()
    if (statusRead.status === 'error') return unreadable(statusRead.error)
    const status = statusRead.data
    const outcome = jobOutcome({
      working: status.installing,
      ready: status.ready,
      error: status.error,
    })
    if (outcome) return outcome
  }
}

/**
 * The Claude Agent SDK, only when the default model goes through Claude
 * Code. Its problem, if any, is Claude Code's own readiness in words.
 */
async function runSdk(): Promise<Outcome> {
  const prepared = await client.prepareClaudeSdk()
  if (prepared.status === 'error')
    return { state: 'failed', error: plainError(prepared.error) }
  if (!prepared.data.applies) return { state: 'skipped' }
  return prepared.data.problem
    ? { state: 'failed', error: prepared.data.problem }
    : { state: 'done' }
}

function run(id: ReadyItemId): Promise<Outcome> {
  switch (id) {
    case 'docker':
      return runDocker()
    case 'harness':
      return runImage('harness')
    case 'runtime':
      return runImage('runtime')
    case 'tools':
      return runTools()
    case 'sdk':
      return runSdk()
  }
}

export const useReadyStore = create<ReadyState>()(
  devtools(
    (set, get) => {
      /** Starts what can start; each finish calls this again */
      const drive = () => {
        const round = generation
        const settled = settle(get().items)
        set({ items: settled }, undefined, 'ready/settle')
        for (const id of startable(settled)) {
          set(
            state => ({ items: withState(state.items, id, 'running') }),
            undefined,
            'ready/run'
          )
          void run(id)
            .catch((e: unknown): Outcome => ({
              state: 'failed',
              error: plainError(e instanceof Error ? e.message : String(e)),
            }))
            .then(outcome => {
              if (round !== generation) return
              set(
                state => ({
                  items: withState(
                    state.items,
                    id,
                    outcome.state,
                    outcome.state === 'failed' ? outcome.error : null
                  ),
                }),
                undefined,
                'ready/finish'
              )
              drive()
            })
        }
      }
      return {
        items: initialItems(),
        started: false,
        start: () => {
          if (get().started) return
          set({ started: true }, undefined, 'ready/start')
          drive()
        },
        reset: () => {
          generation += 1
          set(
            { items: initialItems(), started: false },
            undefined,
            'ready/reset'
          )
        },
        retry: id => {
          if (get().items.find(item => item.id === id)?.state === 'running')
            return
          set(
            state => ({ items: retryItem(state.items, id) }),
            undefined,
            'ready/retry'
          )
          drive()
        },
      }
    },
    { name: 'ready-store' }
  )
)

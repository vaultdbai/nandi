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
}

type Outcome = { state: 'done' | 'skipped' } | { state: 'failed'; error: string }

const sleep = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms))

async function runDocker(): Promise<Outcome> {
  const report = await client.checkMachine(true)
  if (report.status === 'error')
    return { state: 'failed', error: plainError(report.error) }
  return report.data.dockerReady
    ? { state: 'done' }
    : { state: 'failed', error: DOCKER_NOT_READY }
}

async function runImage(image: SandboxImage): Promise<Outcome> {
  const read = async () => {
    const status = await client.getImageStatus(image)
    return status.status === 'ok' ? status.data : null
  }
  const first = await read()
  if (!first) return { state: 'failed', error: '' }
  if (first.present && first.current) return { state: 'done' }
  // A pull the core already started (a run needed it) is joined, not doubled
  if (!first.pulling && !first.building) {
    const started = await client.pullImage(image)
    if (started.status === 'error')
      return { state: 'failed', error: plainError(started.error) }
  }
  for (;;) {
    await sleep(POLL_MS)
    const status = await read()
    if (!status) return { state: 'failed', error: '' }
    const outcome = jobOutcome({
      working: status.pulling || status.building,
      ready: status.present && status.current,
      error: status.error,
    })
    if (outcome) return outcome
  }
}

async function runTools(): Promise<Outcome> {
  const read = async () => {
    const status = await client.getToolsStatus('claudeCode')
    return status.status === 'ok' ? status.data : null
  }
  const first = await read()
  if (!first) return { state: 'failed', error: '' }
  if (first.ready) return { state: 'done' }
  if (!first.installing) {
    const started = await client.installTools('claudeCode')
    if (started.status === 'error')
      return { state: 'failed', error: plainError(started.error) }
  }
  for (;;) {
    await sleep(POLL_MS)
    const status = await read()
    if (!status) return { state: 'failed', error: '' }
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
        const settled = settle(get().items)
        set({ items: settled }, undefined, 'ready/settle')
        for (const id of startable(settled)) {
          set(
            state => ({ items: withState(state.items, id, 'running') }),
            undefined,
            'ready/run'
          )
          void run(id)
            .catch(
              (e: unknown): Outcome => ({
                state: 'failed',
                error: plainError(e instanceof Error ? e.message : String(e)),
              })
            )
            .then(outcome => {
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

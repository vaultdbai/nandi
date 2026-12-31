/**
 * The last setup step, "Getting Nandi ready": the downloads and installs
 * every person needs, in the order they can run. Pure: what each item is,
 * which can start now and what a finished one means for the rest. The
 * store (`ready-store.ts`) runs them.
 */

export const READY_ITEMS = [
  'docker',
  'harness',
  'runtime',
  'tools',
  'sdk',
] as const
export type ReadyItemId = (typeof READY_ITEMS)[number]

export type ReadyState = 'pending' | 'running' | 'done' | 'skipped' | 'failed'

export interface ReadyItem {
  id: ReadyItemId
  state: ReadyState
  /** Plain words for a failure; `null` otherwise */
  error: string | null
}

/**
 * `needs`: the item is skipped when one of these did not finish `done`
 * (without Docker there is nothing to pull). `after`: only the order, the
 * item still runs when these failed.
 */
const PLAN: Record<ReadyItemId, { needs: ReadyItemId[]; after: ReadyItemId[] }> =
  {
    docker: { needs: [], after: [] },
    harness: { needs: ['docker'], after: [] },
    runtime: { needs: ['docker'], after: ['harness'] },
    tools: { needs: ['harness'], after: [] },
    sdk: { needs: [], after: [] },
  }

/** The guide topics a failed item points to (`help.topics.<id>`) */
export const READY_TOPICS: Record<ReadyItemId, string[]> = {
  docker: ['install-docker'],
  harness: ['agent-images', 'package-registries'],
  runtime: ['agent-images', 'package-registries'],
  tools: ['agent-images', 'package-registries'],
  sdk: ['claude-sign-in', 'package-registries'],
}

export function initialItems(): ReadyItem[] {
  return READY_ITEMS.map(id => ({ id, state: 'pending', error: null }))
}

const isFinished = (state: ReadyState) =>
  state !== 'pending' && state !== 'running'

function stateOf(items: ReadyItem[], id: ReadyItemId): ReadyState {
  return items.find(item => item.id === id)?.state ?? 'pending'
}

/** Marks pending items skipped when something they need did not finish */
export function settle(items: ReadyItem[]): ReadyItem[] {
  let current = items
  let changed = true
  while (changed) {
    changed = false
    const before = current
    current = before.map(item => {
      if (item.state !== 'pending') return item
      const blocked = PLAN[item.id].needs.some(need => {
        const state = stateOf(before, need)
        return isFinished(state) && state !== 'done'
      })
      if (!blocked) return item
      changed = true
      return { ...item, state: 'skipped' }
    })
  }
  return current
}

/** The pending items that can start now, in order */
export function startable(items: ReadyItem[]): ReadyItemId[] {
  const settled = settle(items)
  return settled
    .filter(item => item.state === 'pending')
    .filter(item =>
      [...PLAN[item.id].needs, ...PLAN[item.id].after].every(id =>
        isFinished(stateOf(settled, id))
      )
    )
    .map(item => item.id)
}

export function withState(
  items: ReadyItem[],
  id: ReadyItemId,
  state: ReadyState,
  error: string | null = null
): ReadyItem[] {
  return items.map(item => (item.id === id ? { ...item, state, error } : item))
}

export function allFinished(items: ReadyItem[]): boolean {
  return settle(items).every(item => isFinished(item.state))
}

export function anyRunning(items: ReadyItem[]): boolean {
  return items.some(item => item.state === 'running')
}

/**
 * Items to run again: everything that is not `done`, back to pending (a
 * retry of one item, or setup run again)
 */
export function reopen(items: ReadyItem[], only?: ReadyItemId): ReadyItem[] {
  return items.map(item =>
    (only ? item.id === only : item.state !== 'done') &&
    item.state !== 'running'
      ? { ...item, state: 'pending', error: null }
      : item
  )
}

/** Retrying one item also reopens what was skipped for want of it */
export function retryItem(items: ReadyItem[], id: ReadyItemId): ReadyItem[] {
  return items.map(item =>
    item.id === id || item.state === 'skipped'
      ? { ...item, state: 'pending', error: null }
      : item
  )
}

/**
 * Whether the image or tools job described by `status` is over, and how:
 * `done`, `failed` with its words, or still going (`null`)
 */
export function jobOutcome(status: {
  working: boolean
  ready: boolean
  error: string | null
}): { state: 'done' } | { state: 'failed'; error: string } | null {
  if (status.working) return null
  if (status.ready) return { state: 'done' }
  return { state: 'failed', error: status.error ?? '' }
}

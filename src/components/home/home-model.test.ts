import { describe, expect, it } from 'vitest'
import type { Problem, WorkItem } from '@/lib/bindings'
import { run } from '@/test/fixtures'
import { activityRows, delegationRow } from './activity-model'
import {
  buildHomeFeed,
  isStale,
  MAX_RECENT,
  problemCards,
  STALE_AFTER_MS,
  workRow,
} from './home-model'

const NOW = new Date(2026, 9, 18, 15, 0).getTime()
const MIN = 60_000
const names = (id: string) => id

function item(overrides: Partial<WorkItem>): WorkItem {
  return {
    id: 'w1',
    kind: 'workflow',
    title: 'Daily digest',
    state: 'active',
    owner: null,
    progress: { completedSteps: 1, totalSteps: 4, percent: 25 },
    nextAction: null,
    workflowId: 'digest',
    rating: null,
    startedAt: NOW - 10 * MIN,
    updatedAt: NOW - MIN,
    ...overrides,
  }
}

describe('workRow', () => {
  it('shows a workflow with its step count and retries a failed one', () => {
    expect(workRow(item({}))).toMatchObject({
      status: 'running',
      source: { kind: 'workflow' },
      progress: { done: 1, total: 4 },
      view: { kind: 'work-item', id: 'w1' },
      retry: null,
    })
    expect(workRow(item({ state: 'failed' })).retry).toEqual({
      kind: 'workflow',
      workflowId: 'digest',
    })
  })

  it('rates a finished delegation and retries a failed one as a new attempt', () => {
    const done = workRow(
      item({ id: 't1', kind: 'task', state: 'done', owner: 'Priya' })
    )
    expect(done.source).toEqual({ kind: 'to', name: 'Priya' })
    expect(done.rating).toEqual({ workId: 't1', value: null })
    expect(done.view).toEqual({ kind: 'request', requestId: 't1' })
    expect(
      workRow(item({ id: 't1', kind: 'task', state: 'failed' })).retry
    ).toEqual({ kind: 'request', requestId: 't1' })
  })

  it('shows when Nandi tries a failed run again, and retries it once it gave up', () => {
    const trigger = { id: 'run-9', kind: 'trigger', workflowId: null } as const
    const waiting = workRow(
      item({
        ...trigger,
        state: 'waiting',
        nextAction: {
          description: 'Nandi tries run run-9 again',
          kind: 'auto',
          deadline: NOW + 2 * MIN,
          reasonKind: null,
          target: {
            runId: 'run-9',
            stepId: null,
            agentId: 'nandi',
            taskId: null,
          },
        },
      })
    )
    expect(waiting).toMatchObject({ status: 'waiting', retryAt: NOW + 2 * MIN })
    expect(waiting.retry).toBeNull()
    const failed = workRow(item({ ...trigger, state: 'failed' }))
    expect(failed).toMatchObject({
      retryAt: null,
      retry: { kind: 'run', runId: 'run-9' },
    })
  })
})

describe('buildHomeFeed', () => {
  it("lists running work oldest first, without what's in the Inbox", () => {
    const feed = buildHomeFeed({
      now: NOW,
      work: [
        item({ id: 'later', startedAt: NOW - MIN }),
        item({ id: 'first', startedAt: NOW - 5 * MIN }),
        item({
          id: 'approve',
          state: 'waiting',
          nextAction: {
            description: '',
            kind: 'approval',
            deadline: null,
          } as WorkItem['nextAction'],
        }),
      ],
      activity: activityRows(
        [
          run('r1', 'writer', { status: 'running', startedAt: NOW - 3 * MIN }),
          // Waiting on an approval: the Inbox has it
          run('r2', 'writer', { status: 'awaitingApproval' }),
          // Started by a workflow: shown as the workflow
          run('r3', 'writer', { status: 'running', sourceType: 'workflow' }),
        ],
        [],
        names
      ),
    })
    expect(feed.running.map(r => r.id)).toEqual([
      'work:first',
      'run:r1',
      'work:later',
    ])
  })

  it('shows at most 8 recent results from the last day, newest first', () => {
    const runs = Array.from({ length: 12 }, (_, i) =>
      run(`r${i}`, 'writer', {
        status: 'completed',
        startedAt: NOW - (i + 1) * MIN,
        endedAt: NOW - i * MIN,
      })
    )
    const old = run('old', 'writer', {
      status: 'completed',
      startedAt: NOW - 30 * 60 * MIN,
      endedAt: NOW - 26 * 60 * MIN,
    })
    const feed = buildHomeFeed({
      now: NOW,
      work: [],
      activity: activityRows([...runs, old], [], names),
    })
    expect(feed.recent).toHaveLength(MAX_RECENT)
    expect(feed.recent[0]?.id).toBe('run:r0')
    expect(feed.recent.some(r => r.id === 'run:old')).toBe(false)
  })

  it('shows a delegation once: its work item wins over its history row', () => {
    const feed = buildHomeFeed({
      now: NOW,
      work: [item({ id: 't1', kind: 'task', state: 'done', updatedAt: NOW })],
      activity: [
        delegationRow({
          taskId: 't1',
          providerAgent: 'p/a',
          output: null,
          status: 'completed',
          durationMs: 1,
          tokensIn: 0,
          tokensOut: 0,
          error: null,
          direction: 'outbound',
          capability: 'c',
          requesterAgent: 'me/w',
          providerOwner: 'P',
          requesterOwner: null,
          input: 'x',
          startedAt: NOW - MIN,
          endedAt: NOW,
        }),
      ],
    })
    expect(feed.recent.map(r => r.id)).toEqual(['work:t1'])
  })

  it('flags a running row with no update for over 10 minutes', () => {
    const row = workRow(item({ updatedAt: NOW - STALE_AFTER_MS - 1 }))
    expect(isStale(row, NOW)).toBe(true)
    expect(isStale(workRow(item({})), NOW)).toBe(false)
  })
})

describe('problemCards', () => {
  const base: Problem = {
    id: 'image:runtime:imagePullFailed',
    source: 'image:runtime',
    code: 'imagePullFailed',
    message: 'timed out',
    helpTopic: 'image-pull-failed',
    retry: { kind: 'pullImage', image: 'runtime' },
    firstSeen: 1,
    lastSeen: 2,
  }

  it('keeps the order and says which can be tried again', () => {
    const cards = problemCards([
      base,
      { ...base, id: 'b', helpTopic: null, retry: null },
    ])
    expect(cards.map(card => card.id)).toEqual([base.id, 'b'])
    expect(cards[0]).toMatchObject({
      canRetry: true,
      helpTopic: 'image-pull-failed',
    })
    expect(cards[1]).toMatchObject({ canRetry: false, helpTopic: null })
  })
})

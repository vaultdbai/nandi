import { describe, expect, it } from 'vitest'
import type { RunSummary } from '@/lib/bindings'
import {
  canReplay,
  replayRequest,
  shortRunId,
  stepNumbers,
} from './run-replay-model'
import type { TimelineStep } from './run-detail-model'

const run = (patch: Partial<RunSummary>): RunSummary =>
  ({
    id: 'r1',
    agentId: 'writer',
    status: 'completed',
    parentRunId: null,
    ...patch,
  }) as RunSummary

const step = (id: string, kind: TimelineStep['kind']): TimelineStep => ({
  id,
  at: 0,
  kind,
  state: 'done',
  description: '',
})

describe('canReplay', () => {
  it('takes finished runs of an agent', () => {
    for (const status of ['completed', 'failed', 'cancelled'] as const) {
      expect(canReplay(run({ status }))).toBe(true)
    }
  })

  it('refuses runs still going, Ask, and compaction continuations', () => {
    for (const status of [
      'running',
      'queued',
      'awaitingApproval',
      'compacted',
    ] as const) {
      expect(canReplay(run({ status }))).toBe(false)
    }
    expect(canReplay(run({ agentId: '@studio' }))).toBe(false)
    expect(canReplay(run({ parentRunId: 'r0' }))).toBe(false)
  })
})

describe('stepNumbers', () => {
  it('numbers only the agent replies, from 1', () => {
    const numbers = stepNumbers([
      step('start', 'started'),
      step('u1', 'request'),
      step('a0', 'reply'),
      step('c1', 'tool'),
      step('a1', 'reply'),
      step('end', 'finished'),
    ])
    expect([...numbers]).toEqual([
      ['a0', 1],
      ['a1', 2],
    ])
  })
})

describe('replayRequest', () => {
  it('leaves blank fields out', () => {
    expect(replayRequest('r1', 'a1', '  ', '')).toEqual({
      runId: 'r1',
      fromMessageId: 'a1',
      instruction: null,
      model: null,
    })
    expect(
      replayRequest('r1', 'a1', ' Be brief. ', ' deepseek:deepseek-pro ')
    ).toEqual({
      runId: 'r1',
      fromMessageId: 'a1',
      instruction: 'Be brief.',
      model: 'deepseek:deepseek-pro',
    })
  })

  it('shortens run IDs', () => {
    expect(shortRunId('12345678-aaaa-bbbb')).toBe('12345678')
    expect(shortRunId('r1')).toBe('r1')
  })
})

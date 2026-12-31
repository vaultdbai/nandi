import { describe, expect, it } from 'vitest'
import type { ChatMessage, RunDetail, RunStatus } from '@/lib/bindings'
import {
  buildReceipt,
  failedRuns,
  receiptAnchors,
  workStartRequestId,
} from './run-receipt-model'

const agent = (id: string, runId: string | null): ChatMessage => ({
  kind: 'agent',
  id,
  runId,
  createdAt: 1,
  content: 'hi',
})

const approval = (
  id: string,
  status: 'approved' | 'rejected' | 'pending' | 'expired'
): ChatMessage => ({
  kind: 'approval',
  id,
  runId: 'r1',
  createdAt: 1,
  tool: 'write_file',
  args: {},
  status,
  expiresAt: null,
})

const detail = (status: RunStatus, messages: ChatMessage[] = []) =>
  ({ run: { status }, messages }) as unknown as Pick<
    RunDetail,
    'run' | 'messages'
  >

describe('receiptAnchors', () => {
  it('points at the last message of each run', () => {
    const anchors = receiptAnchors([
      agent('a', 'r1'),
      agent('b', 'r2'),
      agent('c', 'r1'),
      agent('d', null),
    ])
    expect([...anchors]).toEqual([
      ['b', 'r2'],
      ['c', 'r1'],
    ])
  })
})

describe('buildReceipt', () => {
  it('has none while the run is going or carried on by a compaction', () => {
    for (const status of [
      'queued',
      'running',
      'awaitingApproval',
      'awaitingChildren',
      'compacted',
    ] as const) {
      expect(buildReceipt(detail(status), [])).toBeNull()
    }
  })

  it('is quiet for a clean run with nothing to show', () => {
    expect(buildReceipt(detail('completed'), [])).toEqual({
      status: 'completed',
      files: [],
      approvals: 0,
      notable: false,
    })
  })

  it('is notable for a bad end, files or decided approvals', () => {
    expect(buildReceipt(detail('failed'), [])?.notable).toBe(true)
    expect(buildReceipt(detail('cancelled'), [])?.notable).toBe(true)
    expect(buildReceipt(detail('completed'), ['a.md'])).toMatchObject({
      files: ['a.md'],
      notable: true,
    })
    const decided = buildReceipt(
      detail('completed', [
        approval('x', 'approved'),
        approval('y', 'rejected'),
        approval('z', 'pending'),
        approval('w', 'expired'),
      ]),
      []
    )
    expect(decided).toMatchObject({ approvals: 2, notable: true })
  })
})

describe('workStartRequestId', () => {
  const call = (
    over: Partial<Extract<ChatMessage, { kind: 'toolCall' }>>
  ): ChatMessage => ({
    kind: 'toolCall',
    id: 'm',
    runId: 'r1',
    createdAt: 1,
    tool: 'work_start',
    args: {},
    status: 'done',
    result: JSON.stringify({ request_id: 'req-1', status: 'running' }),
    isError: false,
    ...over,
  })

  it('reads the request ID from a finished work_start call', () => {
    expect(workStartRequestId(call({}))).toBe('req-1')
  })

  it('ignores other tools, failures, running calls and odd results', () => {
    expect(workStartRequestId(call({ tool: 'work_update' }))).toBeNull()
    expect(workStartRequestId(call({ isError: true }))).toBeNull()
    expect(workStartRequestId(call({ status: 'running' }))).toBeNull()
    expect(workStartRequestId(call({ result: 'not json' }))).toBeNull()
    expect(workStartRequestId(call({ result: '{"request_id":3}' }))).toBeNull()
    expect(workStartRequestId(call({ result: null }))).toBeNull()
    expect(workStartRequestId(agent('a', 'r1'))).toBeNull()
  })
})

describe('failedRuns', () => {
  it('names the runs that have an error message', () => {
    const error: ChatMessage = {
      kind: 'error',
      id: 'e',
      runId: 'r2',
      createdAt: 1,
      content: 'boom',
    }
    expect(failedRuns([agent('a', 'r1'), error, agent('b', null)])).toEqual(
      new Set(['r2'])
    )
  })
})

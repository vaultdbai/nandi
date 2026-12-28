import { describe, expect, it } from 'vitest'
import type { UiMessage } from '@/types/agent'
import { foldSteps } from './steps-model'

const said = (id: string): UiMessage => ({
  kind: 'agent',
  id,
  runId: 'r1',
  createdAt: 0,
  content: id,
})

const call = (
  id: string,
  tool = 'fs_read',
  outcome: { result: string | null; isError: boolean } = {
    result: null,
    isError: false,
  }
): UiMessage => ({
  kind: 'toolCall',
  id,
  runId: 'r1',
  createdAt: 0,
  tool,
  args: {},
  status: 'done',
  ...outcome,
})

describe('foldSteps', () => {
  it('folds each stretch of tool calls, keeping words and cards apart', () => {
    const items = foldSteps([
      said('a'),
      call('t1'),
      call('t2'),
      call('plan', 'plan_set'),
      call('t3'),
      said('b'),
    ])
    expect(
      items.map(item =>
        item.kind === 'steps'
          ? item.messages.map(m => m.id).join('+')
          : item.message.id
      )
    ).toEqual(['a', 't1+t2', 'plan', 't3', 'b'])
    expect(items[1]).toMatchObject({ kind: 'steps', id: 'steps:t1' })
  })

  it('keeps the work of another agent out of the steps', () => {
    const items = foldSteps([call('t1'), call('d1', 'delegate_to_agent')])
    expect(items.map(item => item.kind)).toEqual(['steps', 'message'])
  })

  it('keeps a failed call out of the steps, in full', () => {
    const failed = call('t2', 'write_file', {
      result: 'Path is outside your folders',
      isError: true,
    })
    const items = foldSteps([call('t1'), failed, call('t3')])
    expect(
      items.map(item =>
        item.kind === 'steps'
          ? item.messages.map(m => m.id).join('+')
          : item.message.id
      )
    ).toEqual(['t1', 't2', 't3'])
    expect(items[1]).toMatchObject({ kind: 'message' })
  })

  it('leaves a chat with no steps as it is', () => {
    expect(foldSteps([said('a')])).toEqual([
      { kind: 'message', message: said('a') },
    ])
  })
})

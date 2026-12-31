import { describe, expect, it } from 'vitest'
import {
  allFinished,
  initialItems,
  jobOutcome,
  reopen,
  retryItem,
  settle,
  startable,
  withState,
} from './ready-model'

describe('getting Nandi ready', () => {
  it('starts with Docker and the SDK, which need nothing', () => {
    expect(startable(initialItems())).toEqual(['docker', 'sdk'])
  })

  it('pulls the harness, then the runtime, then the tools', () => {
    let items = withState(initialItems(), 'docker', 'done')
    expect(startable(items)).toEqual(['harness', 'sdk'])
    items = withState(items, 'harness', 'running')
    expect(startable(items)).toEqual(['sdk'])
    items = withState(items, 'harness', 'done')
    expect(startable(items)).toEqual(['runtime', 'tools', 'sdk'])
  })

  it('skips everything that needs Docker when Docker is missing', () => {
    const items = settle(withState(initialItems(), 'docker', 'failed', 'x'))
    const states = Object.fromEntries(items.map(i => [i.id, i.state]))
    expect(states).toEqual({
      docker: 'failed',
      harness: 'skipped',
      runtime: 'skipped',
      tools: 'skipped',
      sdk: 'pending',
    })
    expect(startable(items)).toEqual(['sdk'])
  })

  it('still pulls the runtime when the harness failed, but not the tools', () => {
    const items = settle(
      withState(
        withState(initialItems(), 'docker', 'done'),
        'harness',
        'failed',
        'no'
      )
    )
    expect(startable(items)).toContain('runtime')
    expect(items.find(i => i.id === 'tools')?.state).toBe('skipped')
  })

  it('is finished when nothing is pending or running', () => {
    let items = initialItems()
    expect(allFinished(items)).toBe(false)
    for (const id of ['docker', 'harness', 'runtime', 'tools', 'sdk'] as const)
      items = withState(items, id, 'done')
    expect(allFinished(items)).toBe(true)
  })

  it('reopens failed and skipped items, or only the one retried', () => {
    const items = withState(
      withState(initialItems(), 'docker', 'done'),
      'sdk',
      'failed',
      'Claude Code is not installed'
    )
    expect(reopen(items).find(i => i.id === 'sdk')).toMatchObject({
      state: 'pending',
      error: null,
    })
    expect(reopen(items).find(i => i.id === 'docker')?.state).toBe('done')
    expect(reopen(items, 'docker').find(i => i.id === 'sdk')?.state).toBe(
      'failed'
    )
  })

  it('retrying Docker also reopens what was skipped for it', () => {
    const items = settle(withState(initialItems(), 'docker', 'failed', 'x'))
    const again = retryItem(items, 'docker')
    expect(again.find(i => i.id === 'docker')?.state).toBe('pending')
    expect(again.find(i => i.id === 'harness')?.state).toBe('pending')
  })

  it('reads an image or tools job', () => {
    expect(jobOutcome({ working: true, ready: false, error: null })).toBeNull()
    expect(jobOutcome({ working: false, ready: true, error: null })).toEqual({
      state: 'done',
    })
    expect(
      jobOutcome({ working: false, ready: false, error: 'pull denied' })
    ).toEqual({ state: 'failed', error: 'pull denied' })
  })
})

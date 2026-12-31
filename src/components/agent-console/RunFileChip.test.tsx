import { render, screen } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import { RunFileChip } from './RunFileChip'
import { RunFileScopeContext } from './run-file-scope'

describe('RunFileChip', () => {
  it('is a button for a run of this conversation, with the extension shown', () => {
    render(
      <RunFileScopeContext value={{ agentId: 'a', runIds: new Set(['r1']) }}>
        <RunFileChip runId="r1" name="a-very-long-report-name.pdf" />
      </RunFileScopeContext>
    )
    expect(screen.getByRole('button')).toBeTruthy()
    expect(screen.getByText('.pdf')).toBeTruthy()
  })

  it('stays plain text for another run or outside a conversation', () => {
    const { unmount } = render(
      <RunFileScopeContext value={{ agentId: 'a', runIds: new Set(['r1']) }}>
        <RunFileChip runId="other" name="x.txt" />
      </RunFileScopeContext>
    )
    expect(screen.queryByRole('button')).toBeNull()
    expect(screen.getByText('x.txt')).toBeTruthy()
    unmount()
    render(<RunFileChip runId="r1" name="y.txt" />)
    expect(screen.queryByRole('button')).toBeNull()
  })
})

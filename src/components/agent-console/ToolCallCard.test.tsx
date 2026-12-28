import { describe, expect, it } from 'vitest'
import type { ChatMessage } from '@/types/agent'
import { render, screen } from '@/test/test-utils'
import { ToolCallCard } from './ToolCallCard'

type ToolCallMessage = Extract<ChatMessage, { kind: 'toolCall' }>

const call = (over: Partial<ToolCallMessage> = {}): ToolCallMessage => ({
  kind: 'toolCall',
  id: 't1',
  runId: 'r1',
  createdAt: 0,
  tool: 'write_file',
  args: { path: '/agent/folders/docs/a.md', content: 'x' },
  status: 'done',
  result: 'Wrote 1 characters',
  isError: false,
  ...over,
})

describe('ToolCallCard', () => {
  it('shows why a call failed without being opened', () => {
    render(
      <ToolCallCard
        message={call({
          result: 'docs is shared read-only with this agent',
          isError: true,
        })}
      />
    )
    expect(screen.getByRole('alert')).toHaveTextContent(
      'docs is shared read-only with this agent'
    )
    expect(screen.getByText('Failed')).toBeInTheDocument()
  })

  it('says a failure gave no reason rather than showing nothing', () => {
    render(<ToolCallCard message={call({ result: null, isError: true })} />)
    expect(screen.getByRole('alert')).toHaveTextContent(
      'It failed without saying why.'
    )
  })

  it('keeps a call that worked, or is still running, quiet', () => {
    const { rerender } = render(<ToolCallCard message={call()} />)
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    rerender(
      <ToolCallCard
        message={call({ status: 'running', result: null, isError: false })}
      />
    )
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })
})

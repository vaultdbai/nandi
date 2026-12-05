import { describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen } from '@/test/test-utils'
import { commands } from '@/lib/tauri-bindings'
import { ApprovalRequestCard } from './ApprovalRequestCard'

const wait = {
  id: 'ap-1',
  tool: 'continue_run',
  args: {
    middleware: 'token_budget',
    reason: 'This run used 150 tokens of 100.',
    scope: 'run',
    used: 150,
    limit: 100,
    costUsd: 0.25,
    allowTokens: 50,
  },
  status: 'pending' as const,
  createdAt: Date.now(),
  expiresAt: null,
}

const decide = vi.fn().mockResolvedValue(true)

describe('BudgetWaitCard', () => {
  it('says used of limit and the cost, and allows the offered tokens', async () => {
    const user = userEvent.setup()
    render(<ApprovalRequestCard message={wait} onDecide={decide} />)
    expect(screen.getByTestId('budget-wait-card')).toBeInTheDocument()
    expect(
      screen.getByText('This run used 150 tokens of its 100 limit.', {
        exact: false,
      })
    ).toBeInTheDocument()
    expect(screen.getByText('About $0.25 so far.')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Allow 50 more' }))
    expect(commands.answerBudgetWait).toHaveBeenCalledWith('ap-1', 50)
  })

  it('allows the number typed', async () => {
    const user = userEvent.setup()
    render(<ApprovalRequestCard message={wait} onDecide={decide} />)
    const field = screen.getByLabelText('More tokens')
    await user.clear(field)
    await user.type(field, '2000')
    await user.click(screen.getByRole('button', { name: 'Allow 2,000 more' }))
    expect(commands.answerBudgetWait).toHaveBeenCalledWith('ap-1', 2000)
  })

  it('stops the run', async () => {
    const user = userEvent.setup()
    render(<ApprovalRequestCard message={wait} onDecide={decide} />)
    await user.click(screen.getByRole('button', { name: 'Stop the run' }))
    expect(commands.answerBudgetWait).toHaveBeenCalledWith('ap-1', null)
  })

  it('shows no answer buttons in a read-only transcript', () => {
    render(<ApprovalRequestCard message={wait} />)
    expect(screen.queryByRole('button', { name: /Allow/ })).toBeNull()
  })
})

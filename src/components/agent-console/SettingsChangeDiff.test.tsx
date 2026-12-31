import { describe, expect, it, vi } from 'vitest'
import { render, screen } from '@/test/test-utils'
import {
  ApprovalRequestCard,
  type ApprovalCardData,
} from './ApprovalRequestCard'

const NOW = Date.now()

function change(args: ApprovalCardData['args']): ApprovalCardData {
  return {
    id: 'ap1',
    tool: 'settings_change',
    args,
    status: 'pending',
    createdAt: NOW,
    expiresAt: NOW + 24 * 3_600_000,
  }
}

describe('SettingsChangeDiff on the approval card', () => {
  it("shows each field before and after, in Nandi's words, with Approve", () => {
    render(
      <ApprovalRequestCard
        message={change({
          section: 'appearance',
          reason: 'Easier at night',
          before: { theme: 'light', palette: null },
          after: { theme: 'dark', palette: 'aurora' },
        })}
        agentName="Nandi"
        onDecide={vi.fn()}
      />
    )
    expect(
      screen.getByText('Change your appearance settings?')
    ).toBeInTheDocument()
    // Nandi's words stand apart from the heading
    expect(screen.getByTestId('settings-change-reason')).toHaveTextContent(
      "Nandi's reason: Easier at night"
    )
    const diff = screen.getByTestId('settings-change')
    expect(diff).toHaveTextContent('Theme')
    expect(diff).toHaveTextContent('light')
    expect(diff).toHaveTextContent('dark')
    expect(diff).toHaveTextContent('default')
    expect(diff).toHaveTextContent('aurora')
    expect(screen.getByRole('button', { name: /approve/i })).toBeInTheDocument()
  })

  it('formats token caps, and shows no diff for a card with nothing after', () => {
    const { rerender } = render(
      <ApprovalRequestCard
        message={change({
          section: 'budget',
          before: { runTokens: 5000000 },
          after: { runTokens: 1000000 },
        })}
        onDecide={vi.fn()}
      />
    )
    expect(screen.getByTestId('settings-change')).toHaveTextContent('1,000,000')
    rerender(
      <ApprovalRequestCard
        message={change({ section: 'budget', before: {}, after: {} })}
        onDecide={vi.fn()}
      />
    )
    expect(screen.queryByTestId('settings-change')).not.toBeInTheDocument()
  })
})

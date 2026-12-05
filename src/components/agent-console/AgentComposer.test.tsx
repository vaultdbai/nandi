import { beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen } from '@/test/test-utils'
import { AgentComposer } from './AgentComposer'
import type * as Marketplace from '@/hooks/useMarketplace'

const { consent, agent, actions } = vi.hoisted(() => ({
  consent: { data: undefined as { satisfied: boolean } | undefined },
  agent: {
    value: {
      id: 'pr-reviewer',
      name: 'PR Reviewer',
      origin: { kind: 'pack', pack: 'dev' },
    } as { id: string; name: string; origin: { kind: string; pack?: string } },
  },
  actions: { sendAgentMessage: vi.fn(() => Promise.resolve(true)) },
}))

vi.mock('@/lib/client', () => ({
  client: {
    supports: { attachments: false },
    subscribe: () => ({ ready: Promise.resolve(), unsubscribe: vi.fn() }),
  },
  isDesktop: () => false,
}))
vi.mock('@/lib/agent-actions', () => actions)
vi.mock('@/hooks/useMarketplace', async importOriginal => ({
  ...(await importOriginal<typeof Marketplace>()),
  useAgentConsent: () => consent,
}))
vi.mock('@/store/agent-store', () => ({
  useAgent: () => ({ agent: agent.value }),
  useCurrentRun: () => null,
}))
vi.mock('@/components/layout/LlmKeyNotice', () => ({
  LlmKeyNotice: () => null,
}))
vi.mock('@/components/marketplace/ConsentDialog', () => ({
  ConsentDialog: ({ status }: { status: unknown }) =>
    status ? <div role="dialog">consent</div> : null,
}))

describe('AgentComposer', () => {
  beforeEach(() => {
    actions.sendAgentMessage.mockClear()
    agent.value = {
      id: 'pr-reviewer',
      name: 'PR Reviewer',
      origin: { kind: 'pack', pack: 'dev' },
    }
  })

  it('holds messages to a pack agent you have not allowed, and offers the review', async () => {
    consent.data = { satisfied: false }
    render(<AgentComposer agentId="pr-reviewer" />)
    // Enter doesn't send, and what was typed stays
    const box = screen.getByRole('textbox')
    await userEvent.type(box, 'Review my PR{Enter}')
    expect(box).toHaveValue('Review my PR')
    expect(screen.getByRole('status')).toHaveTextContent(
      'PR Reviewer needs your OK'
    )
    await userEvent.click(
      screen.getByRole('button', { name: 'Review and allow' })
    )
    expect(screen.getByRole('dialog')).toBeInTheDocument()
    expect(actions.sendAgentMessage).not.toHaveBeenCalled()
  })

  it('sends to an allowed agent', async () => {
    consent.data = { satisfied: true }
    render(<AgentComposer agentId="pr-reviewer" />)
    expect(screen.queryByRole('status')).toBeNull()
    await userEvent.type(screen.getByRole('textbox'), 'Hi{Enter}')
    expect(actions.sendAgentMessage).toHaveBeenCalledWith(
      'pr-reviewer',
      'Hi',
      []
    )
  })
})

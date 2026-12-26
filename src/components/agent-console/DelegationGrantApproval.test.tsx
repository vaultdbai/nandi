import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { commands } from '@/lib/tauri-bindings'
import { render, screen } from '@/test/test-utils'
import {
  ApprovalRequestCard,
  type ApprovalCardData,
} from './ApprovalRequestCard'

const NOW = Date.now()

const handOff: ApprovalCardData = {
  id: 'ap2',
  tool: 'delegate_to_agent',
  args: {
    capability: 'summarize',
    target: 'papers',
    input: { text: 'the Q3 report' },
  },
  status: 'pending',
  createdAt: NOW,
  expiresAt: NOW + 600_000,
}

const offer = { agentId: 'writer', target: 'papers', targetName: 'Papers' }

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands

describe('a hand-off card with Always allow', () => {
  const originalOffer = mocked.delegationGrantOffer
  const originalAllow = mocked.alwaysAllowDelegation
  const grantOffer = vi.fn()
  const allow = vi.fn()

  beforeEach(() => {
    grantOffer.mockReset()
    allow.mockReset()
    grantOffer.mockResolvedValue({ status: 'ok', data: offer })
    allow.mockResolvedValue({ status: 'ok', data: null })
    mocked.delegationGrantOffer = grantOffer
    mocked.alwaysAllowDelegation = allow
  })

  afterEach(() => {
    mocked.delegationGrantOffer = originalOffer
    mocked.alwaysAllowDelegation = originalAllow
  })

  it('asks the core what it may allow, by the approval only', async () => {
    render(
      <ApprovalRequestCard
        message={handOff}
        agentName="Writer"
        onDecide={vi.fn(async () => true)}
      />
    )
    expect(
      await screen.findByRole('button', {
        name: 'Always allow handing work to Papers',
      })
    ).toBeInTheDocument()
    expect(grantOffer).toHaveBeenCalledWith('ap2')
    expect(screen.getByRole('button', { name: 'Allow once' })).toBeEnabled()
  })

  it('allows once without granting anything', async () => {
    const user = userEvent.setup()
    const onDecide = vi.fn(async () => true)
    render(
      <ApprovalRequestCard
        message={handOff}
        agentName="Writer"
        onDecide={onDecide}
      />
    )
    await user.click(await screen.findByRole('button', { name: 'Allow once' }))
    expect(onDecide).toHaveBeenCalledWith('ap2', 'approved')
    expect(allow).not.toHaveBeenCalled()
  })

  it('grants first, then approves the call', async () => {
    const user = userEvent.setup()
    const onDecide = vi.fn(async () => true)
    render(
      <ApprovalRequestCard
        message={handOff}
        agentName="Writer"
        onDecide={onDecide}
      />
    )
    await user.click(
      await screen.findByRole('button', {
        name: 'Always allow handing work to Papers',
      })
    )
    await waitFor(() => expect(allow).toHaveBeenCalledWith('ap2'))
    await waitFor(() =>
      expect(onDecide).toHaveBeenCalledWith('ap2', 'approved')
    )
  })

  it('leaves the call waiting when the grant fails', async () => {
    const user = userEvent.setup()
    allow.mockResolvedValue({ status: 'error', error: 'Disk is full' })
    const onDecide = vi.fn(async () => true)
    render(
      <ApprovalRequestCard
        message={handOff}
        agentName="Writer"
        onDecide={onDecide}
      />
    )
    await user.click(
      await screen.findByRole('button', {
        name: 'Always allow handing work to Papers',
      })
    )
    await waitFor(() => expect(allow).toHaveBeenCalledWith('ap2'))
    // Still pending and still decidable by hand
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Allow once' })).toBeEnabled()
    )
    expect(onDecide).not.toHaveBeenCalled()
  })

  it('offers nothing when the core offers nothing', async () => {
    grantOffer.mockResolvedValue({ status: 'ok', data: null })
    render(
      <ApprovalRequestCard
        message={handOff}
        agentName="Writer"
        onDecide={vi.fn(async () => true)}
      />
    )
    await waitFor(() => expect(grantOffer).toHaveBeenCalled())
    expect(
      screen.queryByRole('button', { name: /Always allow handing work to/ })
    ).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Approve' })).toBeInTheDocument()
  })

  it('asks for nothing on a call that is not a hand-off, or one already decided', async () => {
    const { rerender } = render(
      <ApprovalRequestCard
        message={{ ...handOff, tool: 'shell', args: { cmd: 'ls' } }}
        agentName="Writer"
        onDecide={vi.fn(async () => true)}
      />
    )
    rerender(
      <ApprovalRequestCard
        message={{ ...handOff, status: 'approved' }}
        agentName="Writer"
      />
    )
    expect(grantOffer).not.toHaveBeenCalled()
  })
})

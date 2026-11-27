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

const signIn: ApprovalCardData = {
  id: 'ap1',
  tool: 'lock_box_sign_in',
  args: {
    title: 'Writer wants to sign in to github.com',
    agent: 'writer',
    site: 'github.com',
    host: 'github.com',
  },
  status: 'pending',
  createdAt: NOW,
  expiresAt: NOW + 600_000,
}

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands

describe('a browser sign-in card', () => {
  const original = mocked.allowLockBoxSignIn
  const allow = vi.fn(async () => ({ status: 'ok' as const, data: null }))

  beforeEach(() => {
    allow.mockClear()
    mocked.allowLockBoxSignIn = allow
  })

  afterEach(() => {
    mocked.allowLockBoxSignIn = original
  })

  it('says who signs in where, and allows once', async () => {
    const user = userEvent.setup()
    const onDecide = vi.fn(async () => true)
    render(
      <ApprovalRequestCard
        message={signIn}
        agentName="Writer"
        onDecide={onDecide}
      />
    )
    expect(
      screen.getByText(/asks to sign in to github.com with your saved password/)
    ).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Allow once' }))
    expect(onDecide).toHaveBeenCalledWith('ap1', 'approved')
    expect(allow).not.toHaveBeenCalled()
  })

  it('always allows the agent on the site, then approves', async () => {
    const user = userEvent.setup()
    const onDecide = vi.fn(async () => true)
    render(
      <ApprovalRequestCard
        message={signIn}
        agentName="Writer"
        onDecide={onDecide}
      />
    )
    await user.click(
      screen.getByRole('button', {
        name: 'Always allow Writer to sign in to github.com',
      })
    )
    await waitFor(() =>
      expect(allow).toHaveBeenCalledWith('writer', 'github.com')
    )
    await waitFor(() =>
      expect(onDecide).toHaveBeenCalledWith('ap1', 'approved')
    )
  })
})

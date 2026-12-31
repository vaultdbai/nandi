import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/test-utils'
import { client } from '@/lib/client'
import { commands } from '@/lib/tauri-bindings'
import { ApprovalRequestCard } from '@/components/agent-console/ApprovalRequestCard'
import { DEFAULT_AGENT, type JsonValue } from '@/lib/bindings'

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands
const original = mocked.answerAccessRequest

const ARGS = {
  agent: DEFAULT_AGENT,
  family: 'email',
  connectors: [{ id: 'outlook', name: 'Outlook' }],
  access: 'read',
  tool: 'email_search',
  details: ['Mail in your inbox'],
  askEveryTime: false,
}

function card(
  args: Record<string, unknown> = ARGS,
  status: 'pending' | 'approved' = 'pending',
  interactive = true
) {
  return (
    <ApprovalRequestCard
      message={{
        id: 'call-1#access',
        tool: 'connector_access',
        args: args as JsonValue,
        status,
        createdAt: Date.now(),
        expiresAt: null,
      }}
      agentName="Nandi"
      onDecide={interactive ? () => Promise.resolve(true) : undefined}
    />
  )
}

const SITE_ARGS = {
  agent: 'browser',
  family: 'site',
  connectors: [],
  access: 'read',
  tool: 'pilot_browser__browser_navigate',
  details: [],
  askEveryTime: false,
  site: {
    host: 'xn--bcher-kva.example',
    display: 'bÃ¼cher.example',
    pilot: 'browser',
    reason: 'Find the opening hours',
    canSave: true,
    subdomains: false,
    also: [],
    wildcard: 'example',
    wildcardDisplay: 'example',
    localPort: null,
  },
}

describe('AccessRequestCard for a site', () => {
  afterEach(() => {
    mocked.answerAccessRequest = original
  })

  it('names the agent, the site decoded and raw, and why', () => {
    render(card(SITE_ARGS))
    expect(
      screen.getByText('Nandi wants to open bÃ¼cher.example')
    ).toBeInTheDocument()
    expect(screen.getByTestId('access-site-raw')).toHaveTextContent(
      'Address: xn--bcher-kva.example'
    )
    expect(screen.getByText('Why: Find the opening hours')).toBeInTheDocument()
    expect(screen.queryByLabelText('Saved (backed up)')).not.toBeInTheDocument()
  })

  it('offers to report each asked host as a tracker, sending only the host', async () => {
    const user = userEvent.setup()
    const opened = vi.spyOn(client, 'openExternal').mockResolvedValue()
    render(
      card({
        ...SITE_ARGS,
        site: { ...SITE_ARGS.site, also: ['stats.example-ads.com'] },
      })
    )
    expect(
      screen.getByRole('button', {
        name: 'Report xn--bcher-kva.example as a tracker',
      })
    ).toBeInTheDocument()
    await user.click(
      screen.getByRole('button', {
        name: 'Report stats.example-ads.com as a tracker',
      })
    )
    const url = new URL(opened.mock.calls[0]?.[0] ?? '')
    expect(url.searchParams.get('host')).toBe('stats.example-ads.com')
    expect(url.toString()).not.toContain('opening')
    opened.mockRestore()
  })

  it('allows the host once with one click', async () => {
    const answer = vi.fn().mockResolvedValue({ status: 'ok', data: null })
    mocked.answerAccessRequest = answer
    render(card(SITE_ARGS))
    await userEvent.click(
      screen.getByRole('button', { name: 'Allow bÃ¼cher.example once' })
    )
    await waitFor(() =>
      expect(answer).toHaveBeenCalledWith(
        'call-1#access',
        'allowOnce',
        false,
        null
      )
    )
  })

  it('always allows its whole domain with one click', async () => {
    const answer = vi.fn().mockResolvedValue({ status: 'ok', data: null })
    mocked.answerAccessRequest = answer
    render(card(SITE_ARGS))
    await userEvent.click(
      screen.getByRole('button', { name: 'Always allow *.example' })
    )
    await waitFor(() =>
      expect(answer).toHaveBeenCalledWith(
        'call-1#access',
        'allowSaved',
        true,
        null
      )
    )
    expect(
      await screen.findByText('Always allowed for this agent')
    ).toBeInTheDocument()
  })

  it("offers only once for an agent whose file can't change", () => {
    render(card({ ...SITE_ARGS, site: { ...SITE_ARGS.site, canSave: false } }))
    expect(
      screen.queryByRole('button', { name: /Always allow/ })
    ).not.toBeInTheDocument()
    expect(
      screen.getByRole('button', { name: 'Allow bÃ¼cher.example once' })
    ).toBeInTheDocument()
  })

  it('offers no wildcard when the core offers none', () => {
    render(
      card({
        ...SITE_ARGS,
        site: { ...SITE_ARGS.site, wildcard: null, wildcardDisplay: null },
      })
    )
    expect(
      screen.queryByRole('button', { name: /\*\./ })
    ).not.toBeInTheDocument()
    expect(
      screen.getByRole('button', { name: 'Always allow bÃ¼cher.example' })
    ).toBeInTheDocument()
  })
})

describe('AccessRequestCard for a port on this computer', () => {
  const LOCAL_ARGS = {
    ...SITE_ARGS,
    site: {
      ...SITE_ARGS.site,
      host: '127.0.0.1:3000',
      display: '127.0.0.1:3000',
      reason: 'Check the dev server',
      wildcard: null,
      wildcardDisplay: null,
      localPort: 3000,
    },
  }

  it('says this computer and the port, with once and always only', () => {
    render(card(LOCAL_ARGS))
    expect(
      screen.getByText('Nandi wants to reach this computer, port 3000')
    ).toBeInTheDocument()
    expect(
      screen.getByRole('button', {
        name: 'Allow this computer, port 3000 once',
      })
    ).toBeInTheDocument()
    expect(
      screen.getByRole('button', {
        name: 'Always allow this computer, port 3000',
      })
    ).toBeInTheDocument()
    expect(
      screen.queryByRole('button', { name: /\*\./ })
    ).not.toBeInTheDocument()
    expect(screen.queryByTestId('access-site-report')).not.toBeInTheDocument()
  })
})

describe('AccessRequestCard', () => {
  afterEach(() => {
    mocked.answerAccessRequest = original
  })

  it('says who wants what, with the details', () => {
    render(card())
    expect(
      screen.getByText('Nandi wants to read your email (Outlook)')
    ).toBeInTheDocument()
    expect(screen.getByText('Mail in your inbox')).toBeInTheDocument()
  })

  it('allows for this agent as saved by default', async () => {
    const answer = vi.fn().mockResolvedValue({ status: 'ok', data: null })
    mocked.answerAccessRequest = answer
    render(card())
    expect(screen.getByLabelText('Saved (backed up)')).toBeChecked()
    await userEvent.click(
      screen.getByRole('button', { name: 'Allow for this agent' })
    )
    await waitFor(() =>
      expect(answer).toHaveBeenCalledWith(
        'call-1#access',
        'allowSaved',
        false,
        null
      )
    )
    expect(
      await screen.findByText('Allowed for this agent (saved)')
    ).toBeInTheDocument()
  })

  it('can keep the grant on this computer only', async () => {
    const answer = vi.fn().mockResolvedValue({ status: 'ok', data: null })
    mocked.answerAccessRequest = answer
    render(card())
    await userEvent.click(screen.getByLabelText('This computer only'))
    await userEvent.click(
      screen.getByRole('button', { name: 'Allow for this agent' })
    )
    await waitFor(() =>
      expect(answer).toHaveBeenCalledWith(
        'call-1#access',
        'allowLocal',
        false,
        null
      )
    )
  })

  it('offers only once when a policy asks every time', async () => {
    const answer = vi.fn().mockResolvedValue({ status: 'ok', data: null })
    mocked.answerAccessRequest = answer
    render(card({ ...ARGS, askEveryTime: true }))
    expect(
      screen.queryByRole('button', { name: 'Allow for this agent' })
    ).not.toBeInTheDocument()
    expect(screen.getByText(/A policy asks every time/)).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: "Don't allow" }))
    await waitFor(() =>
      expect(answer).toHaveBeenCalledWith('call-1#access', 'deny', false, null)
    )
  })

  it('shows the mailboxes and lets the grant cover only some', async () => {
    const answer = vi.fn().mockResolvedValue({ status: 'ok', data: null })
    mocked.answerAccessRequest = answer
    render(card({ ...ARGS, mailboxes: ['me@work.com', 'me@home.com'] }))
    expect(screen.getByTestId('access-mailboxes')).toHaveTextContent(
      'me@work.com, me@home.com'
    )
    await userEvent.click(screen.getByLabelText('me@home.com'))
    await userEvent.click(
      screen.getByRole('button', { name: 'Allow for this agent' })
    )
    await waitFor(() =>
      expect(answer).toHaveBeenCalledWith(
        'call-1#access',
        'allowSaved',
        false,
        ['me@work.com']
      )
    )
  })

  it("can't allow for the agent with no mailbox ticked", async () => {
    render(card({ ...ARGS, mailboxes: ['me@work.com', 'me@home.com'] }))
    await userEvent.click(screen.getByLabelText('me@work.com'))
    await userEvent.click(screen.getByLabelText('me@home.com'))
    expect(
      screen.getByRole('button', { name: 'Allow for this agent' })
    ).toBeDisabled()
  })

  it('says which mailboxes a decided grant covers', () => {
    render(
      card(
        {
          ...ARGS,
          mailboxes: ['me@work.com', 'me@home.com'],
          choice: 'allowSaved',
          grantedMailboxes: ['me@work.com'],
        },
        'approved',
        false
      )
    )
    expect(screen.getByText(/only me@work\.com/)).toBeInTheDocument()
  })

  it('shows the decision and who made it, read-only', () => {
    render(
      card(
        { ...ARGS, choice: 'allowSaved', decidedBy: 'Dev' },
        'approved',
        false
      )
    )
    expect(
      screen.getByText('Allowed for this agent (saved) by Dev')
    ).toBeInTheDocument()
    expect(
      screen.queryByRole('button', { name: 'Allow once' })
    ).not.toBeInTheDocument()
  })

  it('has no answers in a read-only transcript', () => {
    render(card(ARGS, 'pending', false))
    expect(
      screen.queryByRole('button', { name: 'Allow once' })
    ).not.toBeInTheDocument()
  })
})

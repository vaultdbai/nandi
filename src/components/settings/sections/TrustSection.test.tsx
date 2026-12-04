import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/test-utils'
import { commands } from '@/lib/tauri-bindings'
import type { TrustOverview } from '@/lib/bindings'
import { TrustSection } from './TrustSection'

vi.mock('sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() },
}))

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands
const ok = <T,>(data: T) => ({ status: 'ok' as const, data })
const names = [
  'getStandingTrust',
  'setOwnDeviceTrust',
  'removeLockBoxSignIn',
  'setAutoApproveRules',
  'revokeConnectorAccess',
  'removeTrackerGrant',
  'revokePilotCapability',
  'setAgentBrowserProfile',
  'removeAutomation',
  'listAgents',
]

const NOTHING: TrustOverview = {
  phones: [],
  signIns: [],
  autoApprove: [],
  connectorAccess: [],
  keys: [],
  trackers: [],
  pilots: [],
  browserProfiles: [],
  automations: [],
}

const rule = {
  id: 'r1',
  match: { kind: 'emailDomain' as const, domain: 'chase.com' },
  actions: ['start' as const],
}
const grant = {
  agent: 'writer',
  connector: 'gmail',
  access: 'read' as const,
  scope: 'local' as const,
  mailboxes: [],
}

const everything: TrustOverview = {
  phones: [
    {
      deviceId: 'device.1',
      deviceName: "Ada's phone",
      tool: 'todo_done',
      grantedAt: Date.UTC(2026, 10, 20),
    },
  ],
  signIns: [{ agentId: 'writer', site: 'github.com', grantedAt: 1 }],
  autoApprove: [rule],
  connectorAccess: [grant],
  keys: [
    {
      name: 'stripe',
      hosts: ['api.stripe.com'],
      agents: ['writer'],
      lock: 'ask',
    },
  ],
  trackers: [{ agentId: 'writer', host: 'ad.doubleclick.net', grantedAt: 2 }],
  pilots: [
    {
      agentId: 'writer',
      pilotId: 'opendesk',
      pilotName: 'OpenDesk',
      capability: 'file_system',
      grantedAt: 3,
    },
  ],
  browserProfiles: [{ agentId: 'writer', browser: 'edge', grantedAt: null }],
  automations: [
    { id: 'a1', work: 'Supplier invoices to pay', agent: 'writer' },
  ],
}

describe('Settings › Trust', () => {
  const original: Commands = {}

  beforeEach(() => {
    for (const name of names) original[name] = mocked[name]
    mocked.getStandingTrust = vi.fn(async () => ok(everything))
    mocked.setOwnDeviceTrust = vi.fn(async () => ok(null))
    mocked.removeLockBoxSignIn = vi.fn(async () => ok(null))
    mocked.setAutoApproveRules = vi.fn(async () => ok(null))
    mocked.revokeConnectorAccess = vi.fn(async () => ok(null))
    mocked.removeTrackerGrant = vi.fn(async () => ok(null))
    mocked.revokePilotCapability = vi.fn(async () => ok(null))
    mocked.setAgentBrowserProfile = vi.fn(async () => ok(null))
    mocked.removeAutomation = vi.fn(async () => ok(null))
    mocked.listAgents = vi.fn(async () =>
      ok([{ id: 'writer', name: 'Writer' }])
    )
  })

  afterEach(() => {
    Object.assign(mocked, original)
  })

  it('says when nothing is trusted', async () => {
    mocked.getStandingTrust = vi.fn(async () => ok(NOTHING))
    render(<TrustSection />)
    expect(
      await screen.findByText('Nothing is trusted yet.')
    ).toBeInTheDocument()
  })

  it('lists every standing yes, with when it was granted', async () => {
    render(<TrustSection />)
    expect(
      await screen.findByText("Ada's phone: Mark a to-do done, without asking")
    ).toBeInTheDocument()
    expect(
      await screen.findByText('Writer signs in to github.com without asking')
    ).toBeInTheDocument()
    expect(
      screen.getByText(
        "Writer's browser may reach the tracker ad.doubleclick.net"
      )
    ).toBeInTheDocument()
    expect(
      screen.getByText('Writer may use OpenDesk: File system')
    ).toBeInTheDocument()
    expect(
      screen.getByText("Writer's browser uses My Nandi browser (Edge)")
    ).toBeInTheDocument()
    expect(
      screen.getByText('Work like "Supplier invoices to pay" goes to Writer')
    ).toBeInTheDocument()
    // The profile grant is from before dates were kept
    expect(screen.getAllByText(/^Since /).length).toBe(4)
    expect(screen.getByText(/chase\.com/)).toBeInTheDocument()
    expect(screen.getByText('Writer may use gmail (Read)')).toBeInTheDocument()
    expect(
      screen.getByText(/stripe: for Writer, at api.stripe.com/)
    ).toBeInTheDocument()
    expect(
      screen.getByRole('button', { name: 'Open the Lock box' })
    ).toBeInTheDocument()
    expect(
      screen.queryByText('Nothing is trusted yet.')
    ).not.toBeInTheDocument()
  })

  it('removes each through its own command', async () => {
    const user = userEvent.setup()
    render(<TrustSection />)
    await screen.findByText('Writer may use gmail (Read)')
    const remove = (text: string | RegExp) =>
      user.click(
        screen.getByRole('button', {
          name: typeof text === 'string' ? `Remove: ${text}` : text,
        })
      )
    await remove("Ada's phone: Mark a to-do done, without asking")
    await waitFor(() =>
      expect(mocked.setOwnDeviceTrust).toHaveBeenCalledWith(
        'device.1',
        'todo_done',
        false
      )
    )
    await remove('Writer signs in to github.com without asking')
    await waitFor(() =>
      expect(mocked.removeLockBoxSignIn).toHaveBeenCalledWith(
        'writer',
        'github.com'
      )
    )
    await remove(/^Remove: .*chase\.com/)
    await waitFor(() =>
      expect(mocked.setAutoApproveRules).toHaveBeenCalledWith([])
    )
    await remove('Writer may use gmail (Read)')
    await waitFor(() =>
      expect(mocked.revokeConnectorAccess).toHaveBeenCalledWith(grant)
    )
    await remove('Writer may use OpenDesk: File system')
    await waitFor(() =>
      expect(mocked.revokePilotCapability).toHaveBeenCalledWith(
        'writer',
        'opendesk',
        'file_system'
      )
    )
    await remove("Writer's browser uses My Nandi browser (Edge)")
    await waitFor(() =>
      expect(mocked.setAgentBrowserProfile).toHaveBeenCalledWith('writer', null)
    )
    await remove('Work like "Supplier invoices to pay" goes to Writer')
    await waitFor(() =>
      expect(mocked.removeAutomation).toHaveBeenCalledWith('a1')
    )
    await remove("Writer's browser may reach the tracker ad.doubleclick.net")
    await waitFor(() =>
      expect(mocked.removeTrackerGrant).toHaveBeenCalledWith(
        'writer',
        'ad.doubleclick.net'
      )
    )
  })
})

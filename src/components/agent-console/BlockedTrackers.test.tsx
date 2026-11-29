import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/test-utils'
import { client } from '@/lib/client'
import { commands } from '@/lib/tauri-bindings'
import type { RunEventRecord } from '@/lib/bindings'
import { BlockedTrackers } from './BlockedTrackers'

vi.mock('sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() },
}))

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands
const ok = <T,>(data: T) => ({ status: 'ok' as const, data })

const event = (id: number, kind: string, payload: unknown): RunEventRecord =>
  ({ id, runId: 'r1', kind, payload, createdAt: id }) as RunEventRecord

const blocked = [
  event(1, 'agent://trackers_blocked', {
    agentId: 'reader',
    hosts: ['ad.doubleclick.net', 'stats.example-ads.com'],
  }),
  event(2, 'agent://tracker_allowed', {
    agentId: 'reader',
    host: 'stats.example-ads.com',
    always: true,
  }),
]

describe('BlockedTrackers', () => {
  let original: unknown

  beforeEach(() => {
    original = mocked.allowBlockedTracker
    mocked.allowBlockedTracker = vi.fn(async () => ok(null))
  })

  afterEach(() => {
    mocked.allowBlockedTracker = original
  })

  it('shows nothing when no tracker was blocked', () => {
    const { container } = render(
      <BlockedTrackers agentId="reader" runId="r1" active events={[]} />
    )
    expect(container).toBeEmptyDOMElement()
  })

  it('counts the blocked trackers and allows one once or always', async () => {
    const user = userEvent.setup()
    render(
      <BlockedTrackers agentId="reader" runId="r1" active events={blocked} />
    )
    await user.click(screen.getByText('2 trackers blocked'))
    expect(screen.getByText('ad.doubleclick.net')).toBeInTheDocument()
    expect(screen.getByText('Always allowed')).toBeInTheDocument()

    await user.click(
      screen.getByRole('button', {
        name: 'Allow ad.doubleclick.net for this run',
      })
    )
    await waitFor(() =>
      expect(mocked.allowBlockedTracker).toHaveBeenCalledWith(
        'reader',
        'r1',
        'ad.doubleclick.net',
        false
      )
    )
    await user.click(
      screen.getByRole('button', {
        name: 'Always allow ad.doubleclick.net for this agent',
      })
    )
    await waitFor(() =>
      expect(mocked.allowBlockedTracker).toHaveBeenCalledWith(
        'reader',
        'r1',
        'ad.doubleclick.net',
        true
      )
    )
  })

  it('opens a ready-made "not a tracker" issue with only the host', async () => {
    const user = userEvent.setup()
    const opened = vi.spyOn(client, 'openExternal').mockResolvedValue()
    render(
      <BlockedTrackers agentId="reader" runId="r1" active events={blocked} />
    )
    await user.click(screen.getByText('2 trackers blocked'))
    await user.click(
      screen.getByRole('button', {
        name: "Report that ad.doubleclick.net isn't a tracker",
      })
    )
    const url = new URL(opened.mock.calls[0]?.[0] ?? '')
    expect(url.searchParams.get('host')).toBe('ad.doubleclick.net')
    expect(url.searchParams.get('title')).toBe(
      'Not a tracker: ad.doubleclick.net'
    )
    expect(url.toString()).not.toContain('reader')
    expect(url.toString()).not.toContain('r1')
    opened.mockRestore()
  })

  it('offers only Always once the run has ended', async () => {
    const user = userEvent.setup()
    render(
      <BlockedTrackers
        agentId="reader"
        runId="r1"
        active={false}
        events={blocked}
      />
    )
    await user.click(screen.getByText('2 trackers blocked'))
    expect(
      screen.queryByRole('button', { name: /for this run$/ })
    ).not.toBeInTheDocument()
    expect(
      screen.getByRole('button', {
        name: 'Always allow ad.doubleclick.net for this agent',
      })
    ).toBeInTheDocument()
  })
})

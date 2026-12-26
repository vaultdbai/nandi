import { describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { act, render, screen, waitFor } from '@/test/test-utils'
import { commands } from '@/lib/tauri-bindings'
import type { ToolsStatus } from '@/lib/bindings'
import { emitMockEvent } from '@/test/mock-events'
import { HarnessInstall } from './HarnessInstall'

const status = (overrides: Partial<ToolsStatus> = {}): ToolsStatus => ({
  volume: 'nandi-tools-claude-code-abc',
  ready: false,
  installing: false,
  dockerRunning: true,
  downloadBytes: 95 * 1024 * 1024,
  log: [],
  error: null,
  ...overrides,
})

const mock = (data: ToolsStatus) =>
  Object.assign(commands, {
    getToolsStatus: vi.fn().mockResolvedValue({ status: 'ok', data }),
    installHarness: vi.fn().mockResolvedValue({ status: 'ok', data: null }),
  })

describe('HarnessInstall', () => {
  it('installs Claude Code by harness id, with a log while it runs', async () => {
    mock(status())
    const user = userEvent.setup()
    render(<HarnessInstall harnessId="claude-code" />)
    await user.click(await screen.findByRole('button', { name: 'Install' }))
    expect(commands.installHarness).toHaveBeenCalledWith('claude-code')
    mock(status({ installing: true }))
    act(() =>
      emitMockEvent('images://tools', {
        bundle: 'claudeCode',
        downloadBytes: 95 * 1024 * 1024,
        line: 'added 3 packages',
        finished: null,
        error: null,
      })
    )
    expect(
      await screen.findByRole('button', { name: /Installing…/ })
    ).toBeDisabled()
    expect(screen.getByText('added 3 packages')).toBeInTheDocument()
  })

  it('shows a failure with its message and offers Install again', async () => {
    mock(status({ error: 'Couldn’t get Claude Code (E401)' }))
    render(<HarnessInstall harnessId="claude-code" />)
    const state = await screen.findByTestId('harness-install-state')
    await waitFor(() => expect(state).toHaveTextContent('E401'))
    expect(screen.getByRole('button', { name: 'Install' })).toBeEnabled()
  })

  it('shows installed, and offers Update', async () => {
    mock(status({ ready: true }))
    render(<HarnessInstall harnessId="claude-code" />)
    const state = await screen.findByTestId('harness-install-state')
    await waitFor(() =>
      expect(state).toHaveTextContent('Installed in the sandbox')
    )
    expect(screen.getByRole('button', { name: 'Update' })).toBeInTheDocument()
  })

  it('says Gemini CLI is not supported yet and shows nothing for others', () => {
    const { unmount } = render(<HarnessInstall harnessId="gemini-cli" />)
    expect(
      screen.getByTestId('harness-install-unsupported')
    ).toBeInTheDocument()
    unmount()
    render(<HarnessInstall harnessId="codex" />)
    expect(screen.queryByTestId('harness-install')).toBeNull()
  })
})

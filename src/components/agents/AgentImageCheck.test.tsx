import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen } from '@/test/test-utils'
import { commands } from '@/lib/tauri-bindings'
import { AgentImageCheck } from './AgentImageCheck'

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands

describe('AgentImageCheck: build and test', () => {
  const saved: Commands = {}
  beforeEach(() => {
    saved.checkAgentImage = mocked.checkAgentImage
  })
  afterEach(() => {
    mocked.checkAgentImage = saved.checkAgentImage
  })

  const answer = (result: unknown) => {
    const check = vi.fn(async () => result)
    mocked.checkAgentImage = check
    return check
  }

  it('checks the unsaved choice and shows what the test found', async () => {
    const check = answer({
      status: 'ok',
      data: {
        image: 'nandi-agent-image:0123456789abcdef',
        passed: true,
        output: 'Python 3.12.7\ngit: /usr/bin/git',
      },
    })
    const user = userEvent.setup()
    render(
      <AgentImageCheck
        agentId="helper"
        value={{ image: '', baseImage: ' corp/ml:3.11 ' }}
      />
    )
    await user.click(screen.getByRole('button', { name: /build and test/i }))
    expect(check).toHaveBeenCalledWith('helper', null, 'corp/ml:3.11')
    expect(await screen.findByText(/works: Nandi's tools/)).toBeInTheDocument()
    expect(screen.getByText(/git: \/usr\/bin\/git/)).toBeInTheDocument()
  })

  it('says a failed test plainly, with its output', async () => {
    answer({
      status: 'ok',
      data: {
        image: 'nandi-agent-image:0123456789abcdef',
        passed: false,
        output: "Nandi's tool packages (mcp) are missing",
      },
    })
    const user = userEvent.setup()
    render(
      <AgentImageCheck
        agentId="helper"
        value={{ image: '', baseImage: 'corp/ml:3.11' }}
      />
    )
    await user.click(screen.getByRole('button', { name: /build and test/i }))
    expect(
      await screen.findByText(/isn't ready for Nandi's tools/)
    ).toBeInTheDocument()
    expect(screen.getByText(/mcp\) are missing/)).toBeInTheDocument()
  })

  it('shows why the image could not be got ready', async () => {
    answer({
      status: 'error',
      error: "Couldn't download corp/ml:3.11 (not found).",
    })
    const user = userEvent.setup()
    render(
      <AgentImageCheck
        agentId="helper"
        value={{ image: '', baseImage: 'corp/ml:3.11' }}
      />
    )
    await user.click(screen.getByRole('button', { name: /build and test/i }))
    expect(await screen.findByRole('alert')).toHaveTextContent(
      /Couldn't download/
    )
  })
})

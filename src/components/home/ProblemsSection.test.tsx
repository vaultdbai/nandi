import { beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { act, render, screen, waitFor } from '@/test/test-utils'
import { commands } from '@/lib/tauri-bindings'
import type { Problem } from '@/lib/bindings'
import { emitMockEvent } from '@/test/mock-events'
import { ProblemsSection } from './ProblemsSection'

const ok = (data: unknown) => vi.fn().mockResolvedValue({ status: 'ok', data })

function problem(overrides: Partial<Problem> = {}): Problem {
  return {
    id: 'image:runtime:imagePullFailed',
    source: 'image:runtime',
    code: 'imagePullFailed',
    message: "Couldn't download the runtime image (timed out).",
    helpTopic: 'image-pull-failed',
    retry: { kind: 'pullImage', image: 'runtime' },
    firstSeen: 1,
    lastSeen: 2,
    ...overrides,
  }
}

beforeEach(() => {
  Object.assign(commands, {
    listProblems: ok([]),
    helpTopics: ok([
      {
        id: 'image-pull-failed',
        links: [{ target: 'settings:computer', label: 'thisComputer' }],
        values: {},
      },
      {
        id: 'network-create-failed',
        links: [{ target: 'settings:computer', label: 'thisComputer' }],
        values: {
          agentsNetwork: 'nandi-agents-ab12cd34',
          harnessNetwork: 'nandi-harness',
        },
      },
    ]),
    retryProblem: ok(null),
    dismissProblem: ok(null),
  })
})

describe('ProblemsSection', () => {
  it('shows nothing when all is well', async () => {
    render(<ProblemsSection />)
    await waitFor(() => expect(commands.listProblems).toHaveBeenCalled())
    expect(screen.queryByTestId('home-problems')).toBeNull()
  })

  it('lists the message and the help guide suggestion', async () => {
    Object.assign(commands, { listProblems: ok([problem()]) })
    render(<ProblemsSection />)
    expect(await screen.findByText(/timed out/)).toBeInTheDocument()
    expect(
      await screen.findByTestId('help-topic-image-pull-failed')
    ).toBeInTheDocument()
  })

  it("names this home's own Docker network in the fix", async () => {
    Object.assign(commands, {
      listProblems: ok([
        problem({
          code: 'networkCreateFailed',
          helpTopic: 'network-create-failed',
          message: 'Could not create the network',
        }),
      ]),
    })
    render(<ProblemsSection />)
    const fix = await screen.findByTestId('help-topic-network-create-failed')
    expect(fix).toHaveTextContent('docker network rm nandi-agents-ab12cd34')
    expect(fix).not.toHaveTextContent('{{')
  })

  it('tries again and dismisses by problem id', async () => {
    Object.assign(commands, { listProblems: ok([problem()]) })
    const user = userEvent.setup()
    render(<ProblemsSection />)
    await user.click(await screen.findByRole('button', { name: 'Try again' }))
    expect(commands.retryProblem).toHaveBeenCalledWith(
      'image:runtime:imagePullFailed'
    )
    await user.click(screen.getByRole('button', { name: 'Dismiss' }))
    expect(commands.dismissProblem).toHaveBeenCalledWith(
      'image:runtime:imagePullFailed'
    )
  })

  it('has no Try again for a problem that cannot be repeated', async () => {
    Object.assign(commands, {
      listProblems: ok([problem({ retry: null })]),
    })
    render(<ProblemsSection />)
    await screen.findByText(/timed out/)
    expect(screen.queryByRole('button', { name: 'Try again' })).toBeNull()
  })

  it('follows problems://changed', async () => {
    render(<ProblemsSection />)
    await waitFor(() => expect(commands.listProblems).toHaveBeenCalled())
    act(() => emitMockEvent('problems://changed', { problems: [problem()] }))
    expect(await screen.findByText(/timed out/)).toBeInTheDocument()
    act(() => emitMockEvent('problems://changed', { problems: [] }))
    await waitFor(() =>
      expect(screen.queryByTestId('home-problems')).toBeNull()
    )
  })
})

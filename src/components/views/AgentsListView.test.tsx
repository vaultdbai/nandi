import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import userEvent from '@testing-library/user-event'
import { displayAgent } from '@/lib/agent-identity'
import { DEFAULT_AGENT } from '@/lib/bindings'
import { commands } from '@/lib/tauri-bindings'
import { render, screen, within } from '@/test/test-utils'
import { AgentsListView } from './AgentsListView'

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands
const ok = <T,>(data: T) => ({ status: 'ok' as const, data })

describe('AgentsListView', () => {
  const original: Commands = {}

  beforeEach(() => {
    localStorage.clear()
    original.listAgents = mocked.listAgents
    mocked.listAgents = () =>
      Promise.resolve(
        ok([
          { ...displayAgent(DEFAULT_AGENT, 'Default Nandi'), kind: 'default' },
          displayAgent('writer', 'Writer'),
          displayAgent('coder', 'Coder'),
        ])
      )
  })

  afterEach(() => {
    Object.assign(mocked, original)
    localStorage.clear()
  })

  it('lists the person’s own agents, never Nandi', async () => {
    render(<AgentsListView />)
    expect(await screen.findByText('Writer')).toBeInTheDocument()
    expect(screen.queryByText('Default Nandi')).toBeNull()
  })

  it('shows tiles by default and keeps the filters', async () => {
    render(<AgentsListView />)
    expect(await screen.findByTestId('agent-card-writer')).toBeInTheDocument()
    expect(screen.getByTestId('agent-card-coder')).toBeInTheDocument()

    await userEvent.type(screen.getByLabelText('Search agents…'), 'writ')
    expect(screen.getByTestId('agent-card-writer')).toBeInTheDocument()
    expect(screen.queryByTestId('agent-card-coder')).toBeNull()
  })

  it('switches to rows and remembers the choice', async () => {
    const first = render(<AgentsListView />)
    await screen.findByTestId('agent-card-writer')
    const tiles = screen.getByRole('button', { name: 'Tiles' })
    const list = screen.getByRole('button', { name: 'List' })
    expect(tiles).toHaveAttribute('aria-pressed', 'true')

    await userEvent.click(list)
    expect(screen.queryByTestId('agent-card-writer')).toBeNull()
    const rows = within(screen.getByRole('list', { name: 'Agents' }))
    expect(rows.getAllByRole('listitem')).toHaveLength(2)
    expect(list).toHaveAttribute('aria-pressed', 'true')
    expect(localStorage.getItem('agents-layout')).toBe('list')

    // Another visit opens on the rows
    first.unmount()
    render(<AgentsListView />)
    expect(await screen.findByText('Writer')).toBeInTheDocument()
    expect(screen.queryByTestId('agent-card-writer')).toBeNull()
  })
})

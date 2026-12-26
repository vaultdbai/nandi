import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { I18nextProvider } from 'react-i18next'
import { render, screen, waitFor } from '@testing-library/react'
import i18n from '@/i18n/config'
import { commands } from '@/lib/tauri-bindings'
import type { AgentInfo } from '@/types/agent'
import { AgentSettingsTab } from './AgentSettingsTab'

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands
const ok = <T,>(data: T) => ({ status: 'ok' as const, data })

const agent = {
  id: 'writer',
  name: 'Writer',
  kind: 'local',
  origin: { kind: 'local' },
} as unknown as AgentInfo

const definition = (patch: Record<string, unknown> = {}) => ({
  id: 'writer',
  name: 'Writer',
  description: '',
  agentBody: 'Write.',
  instructions: '',
  modelProvider: null,
  modelName: null,
  image: null,
  baseImage: null,
  ports: [],
  memoryMb: null,
  cpu: null,
  capabilities: { tools: [], network: [], pilots: [] },
  readOnly: false,
  allowedTools: null,
  requiresApproval: [],
  networkRules: [],
  workflows: [],
  agentMd: '',
  renderedAgentMd: '',
  sourcePath: '/repo/.nandi/agents/writer/agent.md',
  ...patch,
})

describe('AgentSettingsTab drafts', () => {
  const original: Commands = {}
  let stored: ReturnType<typeof definition>
  let client: QueryClient

  beforeEach(() => {
    for (const name of ['repoLoadEntity', 'repoSaveAgent'])
      original[name] = mocked[name]
    stored = definition()
    mocked.repoLoadEntity = vi.fn(async () => ok(stored))
    mocked.repoSaveAgent = vi.fn(
      async (_id: string, input: { description: string | null }) => {
        // The files come back normalized: trimmed
        stored = definition({
          description: (input.description ?? '').trim(),
          renderedAgentMd: 'saved',
        })
        return ok(agent)
      }
    )
    client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    })
  })

  afterEach(() => {
    Object.assign(mocked, original)
  })

  const renderTab = () =>
    render(
      <QueryClientProvider client={client}>
        <I18nextProvider i18n={i18n}>
          <AgentSettingsTab agent={agent} onDirtyChange={vi.fn()} />
        </I18nextProvider>
      </QueryClientProvider>
    )

  const refetch = () =>
    client.invalidateQueries({ queryKey: ['agent-definition', 'writer'] })

  it('keeps an unsaved edit and follows what changed in the files', async () => {
    const user = userEvent.setup()
    renderTab()
    const field = await screen.findByLabelText('Description')
    await user.type(field, 'Drafts posts')

    // Saved on its own meanwhile (a mount): agent.md and a field the person
    // hasn't touched change
    stored = definition({ name: 'Writer 2', renderedAgentMd: 'with a mount' })
    await refetch()

    await waitFor(() =>
      expect(screen.getByLabelText('Name')).toHaveValue('Writer 2')
    )
    expect(screen.getByLabelText('Description')).toHaveValue('Drafts posts')
    expect(screen.getByRole('button', { name: 'Revert' })).toBeInTheDocument()
  })

  it('keeps the edits when the save fails after a mount landed', async () => {
    const user = userEvent.setup()
    mocked.repoSaveAgent = vi.fn(async () => ({
      status: 'error' as const,
      error: 'Disk full',
    }))
    renderTab()
    const field = await screen.findByLabelText('Description')
    await user.type(field, 'Drafts posts')
    await user.click(await screen.findByRole('button', { name: 'Save' }))
    stored = definition({ name: 'Writer 2', renderedAgentMd: 'with a mount' })
    await refetch()

    await waitFor(() =>
      expect(screen.getByLabelText('Name')).toHaveValue('Writer 2')
    )
    expect(screen.getByLabelText('Description')).toHaveValue('Drafts posts')
  })

  it('is not unsaved after a whitespace-only edit is saved', async () => {
    const user = userEvent.setup()
    stored = definition({ description: 'Drafts posts' })
    mocked.repoSaveAgent = vi.fn(async () => ok(agent))
    renderTab()
    const field = await screen.findByLabelText('Description')
    await user.type(field, '  ')
    await user.click(await screen.findByRole('button', { name: 'Save' }))

    await waitFor(() =>
      expect(
        screen.queryByRole('button', { name: 'Revert' })
      ).not.toBeInTheDocument()
    )
    expect(screen.getByLabelText('Description')).toHaveValue('Drafts posts')
  })

  it('is not unsaved after Save when the files come back normalized', async () => {
    const user = userEvent.setup()
    renderTab()
    const field = await screen.findByLabelText('Description')
    await user.type(field, '  Drafts posts  ')
    await user.click(await screen.findByRole('button', { name: 'Save' }))

    await waitFor(() =>
      expect(screen.getByLabelText('Description')).toHaveValue('Drafts posts')
    )
    expect(
      screen.queryByRole('button', { name: 'Revert' })
    ).not.toBeInTheDocument()
  })
})

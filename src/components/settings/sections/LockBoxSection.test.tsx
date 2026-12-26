import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/test-utils'
import { commands } from '@/lib/tauri-bindings'
import type { EntryView, LockBoxOverview } from '@/lib/bindings'
import { LockBoxSection } from './LockBoxSection'

vi.mock('sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() },
}))

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands
const ok = <T,>(data: T) => ({ status: 'ok' as const, data })
const names = [
  'getLockBox',
  'addLockBoxEntry',
  'updateLockBoxEntry',
  'deleteLockBoxEntry',
  'revealLockBoxEntry',
  'unlockLockBoxKey',
  'lockLockBoxKey',
  'listAgents',
]

const VALUE = 'ghp_never_shown_back_123'

const key: EntryView = {
  id: 'token.1',
  kind: 'token',
  name: 'github',
  title: null,
  username: null,
  url: null,
  hasNotes: false,
  rules: {
    kind: 'token',
    hosts: ['api.github.com'],
    agents: ['writer'],
    lock: 'locked',
    unlockMinutes: 15,
    header: { name: 'authorization', prefix: 'Bearer ' },
    auth: 'header',
  },
  stored: true,
  createdAt: 1,
  updatedAt: 1,
  lastUsedAt: null,
  lastUsedBy: null,
  lastUsedHost: null,
  unlockedUntil: null,
}

const login: EntryView = {
  ...key,
  id: 'login.1',
  kind: 'login',
  name: null,
  title: 'Bank',
  username: 'ada',
  url: 'https://bank.example',
  rules: {
    kind: 'login',
    hosts: ['bank.example'],
    agents: [],
    lock: 'ask',
    unlockMinutes: 15,
    header: null,
    auth: 'header',
  },
}

const overview = (patch: Partial<LockBoxOverview> = {}): LockBoxOverview => ({
  vault: {
    setUp: true,
    unlockedUntil: Date.now() + 600_000,
    unlockMinutes: 15,
    secondStep: 'none',
    secondStepName: null,
  },
  signIns: [],
  entries: [key],
  systemUnlock: 'Windows Hello',
  ...patch,
})

describe('Settings › Lock box', () => {
  const original: Commands = {}

  beforeEach(() => {
    for (const name of names) original[name] = mocked[name]
    mocked.getLockBox = vi.fn(async () => ok(overview()))
    mocked.addLockBoxEntry = vi.fn(async () => ok('token.2'))
    mocked.updateLockBoxEntry = vi.fn(async () => ok(null))
    mocked.deleteLockBoxEntry = vi.fn(async () => ok(null))
    mocked.revealLockBoxEntry = vi.fn(async () =>
      ok({ value: VALUE, notes: null })
    )
    mocked.unlockLockBoxKey = vi.fn(async () => ok(Date.now() + 60_000))
    mocked.lockLockBoxKey = vi.fn(async () => ok(null))
    mocked.listAgents = vi.fn(async () =>
      ok([{ id: 'writer', name: 'Writer' }])
    )
  })

  afterEach(() => {
    Object.assign(mocked, original)
  })

  it('lists each key by its rules, never a value', async () => {
    render(<LockBoxSection />)
    expect(await screen.findByText('github')).toBeInTheDocument()
    expect(screen.getByText('api.github.com')).toBeInTheDocument()
    expect(await screen.findByText('Writer')).toBeInTheDocument()
    expect(screen.getByText('Locked')).toBeInTheDocument()
    expect(screen.getByText('Not used yet')).toBeInTheDocument()
    expect(
      screen.getByRole('button', { name: /Unlock with Windows Hello/ })
    ).toBeInTheDocument()
  })

  it('lists logins beside keys and filters the list by kind', async () => {
    const user = userEvent.setup()
    mocked.getLockBox = vi.fn(async () =>
      ok(overview({ entries: [key, login] }))
    )
    render(<LockBoxSection />)
    expect(await screen.findByText('Bank')).toBeInTheDocument()
    expect(screen.getByText(/^ada/)).toBeInTheDocument()
    expect(screen.getByText('github')).toBeInTheDocument()
    await user.selectOptions(screen.getByLabelText('Show'), 'login')
    expect(screen.getByText('Bank')).toBeInTheDocument()
    expect(screen.queryByText('github')).not.toBeInTheDocument()
    await user.selectOptions(screen.getByLabelText('Show'), 'sshKey')
    expect(screen.getByText('No entries of this kind.')).toBeInTheDocument()
  })

  it('says when Locked keys ask each time on this computer', async () => {
    mocked.getLockBox = vi.fn(async () => ok(overview({ systemUnlock: null })))
    render(<LockBoxSection />)
    expect(
      await screen.findByText(/Locked keys ask each time instead/)
    ).toBeInTheDocument()
    expect(
      screen.queryByRole('button', { name: /Unlock with/ })
    ).not.toBeInTheDocument()
  })

  it('adds nothing and shows nothing until the box is set up and unlocked', async () => {
    mocked.getLockBox = vi.fn(async () =>
      ok(
        overview({
          vault: {
            setUp: true,
            unlockedUntil: null,
            unlockMinutes: 15,
            secondStep: 'none',
            secondStepName: null,
          },
        })
      )
    )
    render(<LockBoxSection />)
    expect(
      await screen.findByText('The Lock box is locked')
    ).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Add an entry' })).toBeDisabled()
    expect(
      screen.getByRole('button', { name: 'Show the value of github' })
    ).toBeDisabled()
  })

  it('adds a key with its value typed once', async () => {
    const user = userEvent.setup()
    mocked.getLockBox = vi.fn(async () => ok(overview({ entries: [] })))
    render(<LockBoxSection />)
    await user.click(
      await screen.findByRole('button', { name: 'Add an entry' })
    )
    await user.selectOptions(screen.getByLabelText('Kind'), 'apiKey')
    await user.type(screen.getByLabelText('Name'), 'github')
    await user.type(screen.getByLabelText('Value'), VALUE)
    await user.type(screen.getByLabelText('Sites'), 'api.github.com')
    await user.click(await screen.findByRole('checkbox', { name: 'Writer' }))
    await user.click(screen.getByRole('button', { name: 'Add' }))
    await waitFor(() => expect(mocked.addLockBoxEntry).toHaveBeenCalled())
    expect(mocked.addLockBoxEntry).toHaveBeenCalledWith({
      kind: 'apiKey',
      name: 'github',
      title: null,
      username: null,
      value: VALUE,
      url: null,
      notes: null,
      rules: {
        kind: 'apiKey',
        hosts: ['api.github.com'],
        agents: ['writer'],
        lock: 'ask',
        unlockMinutes: 15,
        header: { name: 'authorization', prefix: 'Bearer ' },
        auth: 'header',
      },
    })
    await waitFor(() =>
      expect(screen.queryByLabelText('Value')).not.toBeInTheDocument()
    )
  })

  it('adds a login with a title, username, password and website', async () => {
    const user = userEvent.setup()
    mocked.getLockBox = vi.fn(async () => ok(overview({ entries: [] })))
    render(<LockBoxSection />)
    await user.click(
      await screen.findByRole('button', { name: 'Add an entry' })
    )
    await user.type(screen.getByLabelText('Title'), 'Bank')
    await user.type(screen.getByLabelText('Username'), 'ada')
    await user.type(screen.getByLabelText('Password'), 'pw-bank')
    await user.type(screen.getByLabelText('Website'), 'bank.example')
    await user.click(screen.getByRole('button', { name: 'Add' }))
    await waitFor(() => expect(mocked.addLockBoxEntry).toHaveBeenCalled())
    expect(mocked.addLockBoxEntry).toHaveBeenCalledWith({
      kind: 'login',
      name: null,
      title: 'Bank',
      username: 'ada',
      value: 'pw-bank',
      url: 'bank.example',
      notes: null,
      rules: {
        kind: 'login',
        hosts: [],
        agents: [],
        lock: 'ask',
        unlockMinutes: 15,
        header: null,
        auth: 'header',
      },
    })
  })

  it('changes a key without asking for its value again', async () => {
    const user = userEvent.setup()
    render(<LockBoxSection />)
    await user.click(await screen.findByRole('button', { name: 'Edit github' }))
    expect(screen.getByLabelText('Value')).toHaveValue('')
    expect(
      screen.getByText('Leave blank to keep the saved value.')
    ).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Save' }))
    await waitFor(() =>
      expect(mocked.updateLockBoxEntry).toHaveBeenCalledWith({
        id: 'token.1',
        name: 'github',
        title: null,
        username: null,
        value: null,
        url: null,
        notes: null,
        rules: key.rules,
      })
    )
  })

  it('shows a value only to the person who asks, and only once', async () => {
    const user = userEvent.setup()
    render(<LockBoxSection />)
    expect(screen.queryByText(VALUE)).not.toBeInTheDocument()
    await user.click(
      await screen.findByRole('button', { name: 'Show the value of github' })
    )
    await waitFor(() =>
      expect(mocked.revealLockBoxEntry).toHaveBeenCalledWith('token.1')
    )
    expect(await screen.findByText(VALUE)).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Close' }))
    await waitFor(() =>
      expect(screen.queryByText(VALUE)).not.toBeInTheDocument()
    )
    expect(document.body.textContent).not.toContain(VALUE)
  })

  it('deletes an entry after a confirm', async () => {
    const user = userEvent.setup()
    render(<LockBoxSection />)
    await user.click(
      await screen.findByRole('button', { name: 'Delete github' })
    )
    await user.click(screen.getByRole('button', { name: 'Delete' }))
    await waitFor(() =>
      expect(mocked.deleteLockBoxEntry).toHaveBeenCalledWith('token.1')
    )
  })
})

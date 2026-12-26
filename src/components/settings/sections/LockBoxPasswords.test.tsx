import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { open } from '@tauri-apps/plugin-dialog'
import { render, screen, waitFor } from '@/test/test-utils'
import { commands } from '@/lib/tauri-bindings'
import type { ImportPreview } from '@/lib/bindings'
import { LockBoxPasswords } from './LockBoxPasswords'

vi.mock('sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() },
}))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }))

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands
const ok = <T,>(data: T) => ({ status: 'ok' as const, data })
const names = [
  'previewPasswordImport',
  'importPasswords',
  'deleteImportedPasswordFile',
  'removeLockBoxSignIn',
]

const FILE = 'C:/Users/ada/Downloads/Chrome Passwords.csv'

const preview: ImportPreview = {
  rows: [
    {
      line: 2,
      site: 'github.com',
      title: 'GitHub',
      username: 'ada',
      saved: true,
    },
    {
      line: 3,
      site: 'online.bank.example',
      title: null,
      username: 'ada@example.com',
      saved: false,
    },
  ],
  skipped: [{ line: 4, reason: 'notHttps' }],
}

describe('Settings › Lock box › passwords', () => {
  const original: Commands = {}

  beforeEach(() => {
    for (const name of names) original[name] = mocked[name]
    vi.mocked(open).mockResolvedValue(FILE)
    mocked.previewPasswordImport = vi.fn(async () => ok(preview))
    mocked.importPasswords = vi.fn(async () =>
      ok({ added: 1, updated: 1, kept: 0, skipped: 1 })
    )
    mocked.deleteImportedPasswordFile = vi.fn(async () => ok(null))
    mocked.removeLockBoxSignIn = vi.fn(async () => ok(null))
  })

  afterEach(() => {
    Object.assign(mocked, original)
  })

  it('imports only while the box is unlocked', () => {
    render(<LockBoxPasswords signIns={[]} unlocked={false} />)
    expect(screen.getByRole('button', { name: 'Import a CSV' })).toBeDisabled()
  })

  it('previews a CSV, imports it after a yes for saved ones, then offers to delete the file', async () => {
    const user = userEvent.setup()
    render(<LockBoxPasswords signIns={[]} unlocked />)
    await user.click(screen.getByRole('button', { name: 'Import a CSV' }))
    await waitFor(() =>
      expect(mocked.previewPasswordImport).toHaveBeenCalledWith(FILE)
    )
    expect(
      await screen.findByText("2 passwords to import. Passwords aren't shown.")
    ).toBeInTheDocument()
    expect(screen.getByText('online.bank.example')).toBeInTheDocument()
    expect(screen.getByText('Saved already')).toBeInTheDocument()
    expect(screen.getByText('Line 4: not an https site')).toBeInTheDocument()

    await user.click(
      screen.getByRole('checkbox', {
        name: "Update 1 saved password with the file's",
      })
    )
    await user.click(screen.getByRole('button', { name: 'Import' }))
    await waitFor(() =>
      expect(mocked.importPasswords).toHaveBeenCalledWith(FILE, true)
    )
    expect(await screen.findByText('Passwords imported')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Delete the file' }))
    await waitFor(() =>
      expect(mocked.deleteImportedPasswordFile).toHaveBeenCalled()
    )
  })

  it('lists the sign-ins always allowed, each removable', async () => {
    const user = userEvent.setup()
    render(
      <LockBoxPasswords
        signIns={[{ agentId: 'writer', site: 'github.com', grantedAt: 1 }]}
        unlocked
      />
    )
    expect(
      screen.getByText('writer signs in to github.com without asking')
    ).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Remove' }))
    await waitFor(() =>
      expect(mocked.removeLockBoxSignIn).toHaveBeenCalledWith(
        'writer',
        'github.com'
      )
    )
  })
})

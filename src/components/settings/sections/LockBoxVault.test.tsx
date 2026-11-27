import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor, within } from '@/test/test-utils'
import { commands } from '@/lib/tauri-bindings'
import type { SetupPhrase } from '@/lib/bindings'
import { LockBoxVault } from './LockBoxVault'

vi.mock('sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() },
}))

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands
const ok = <T,>(data: T) => ({ status: 'ok' as const, data })
const names = [
  'startLockBoxSetup',
  'finishLockBoxSetup',
  'unlockLockBox',
  'lockLockBox',
  'recoverLockBox',
  'resetLockBox',
  'setLockBoxUnlockMinutes',
]

const PASSWORD = 'a long box password'
const WORDS = Array.from({ length: 24 }, (_, i) => `word${i + 1}`)
const PHRASE: SetupPhrase = { words: WORDS, ask: [2, 9, 17] }

describe('Settings › Lock box › its own lock', () => {
  const original: Commands = {}

  beforeEach(() => {
    for (const name of names) original[name] = mocked[name]
    mocked.startLockBoxSetup = vi.fn(async () => ok(PHRASE))
    mocked.finishLockBoxSetup = vi.fn(async () =>
      ok({
        setUp: true,
        unlockedUntil: Date.now() + 60_000,
        unlockMinutes: 15,
        secondStep: 'none',
        secondStepName: null,
      })
    )
    mocked.unlockLockBox = vi.fn(async () => ok(Date.now() + 60_000))
    mocked.lockLockBox = vi.fn(async () => ok(null))
    mocked.recoverLockBox = vi.fn(async () => ok(Date.now() + 60_000))
    mocked.resetLockBox = vi.fn(async () => ok(null))
    mocked.setLockBoxUnlockMinutes = vi.fn(async () => ok(null))
  })

  afterEach(() => {
    Object.assign(mocked, original)
  })

  it('sets the password up, shows the phrase once and asks 3 words back', async () => {
    const user = userEvent.setup()
    render(
      <LockBoxVault
        vault={{
          setUp: false,
          unlockedUntil: null,
          unlockMinutes: 15,
          secondStep: 'none',
          secondStepName: null,
        }}
      />
    )
    await user.click(screen.getByRole('button', { name: 'Set the password' }))
    const next = screen.getByRole('button', { name: 'Next' })
    await user.type(screen.getByLabelText('Lock box password'), 'short')
    await user.type(screen.getByLabelText('The password again'), 'short')
    expect(next).toBeDisabled()
    expect(
      screen.getByText('Use 12 characters or more, or 5 words or more.')
    ).toBeInTheDocument()

    await user.clear(screen.getByLabelText('Lock box password'))
    await user.clear(screen.getByLabelText('The password again'))
    await user.type(screen.getByLabelText('Lock box password'), PASSWORD)
    await user.type(screen.getByLabelText('The password again'), PASSWORD)
    await user.click(next)
    await waitFor(() =>
      expect(mocked.startLockBoxSetup).toHaveBeenCalledWith(PASSWORD)
    )
    expect(await screen.findByText('word24')).toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'I wrote them down' }))
    expect(screen.queryByText('word24')).not.toBeInTheDocument()
    await user.type(screen.getByLabelText('Word 2'), 'word2')
    await user.type(screen.getByLabelText('Word 9'), 'word9')
    await user.type(screen.getByLabelText('Word 17'), 'word17')
    await user.click(screen.getByRole('button', { name: 'Set the password' }))
    await waitFor(() =>
      expect(mocked.finishLockBoxSetup).toHaveBeenCalledWith([
        'word2',
        'word9',
        'word17',
      ])
    )
  })

  it('unlocks with the box password', async () => {
    const user = userEvent.setup()
    render(
      <LockBoxVault
        vault={{
          setUp: true,
          unlockedUntil: null,
          unlockMinutes: 15,
          secondStep: 'none',
          secondStepName: null,
        }}
      />
    )
    expect(screen.getByText('The Lock box is locked')).toBeInTheDocument()
    await user.type(screen.getByLabelText('Lock box password'), PASSWORD)
    await user.click(screen.getByRole('button', { name: 'Unlock' }))
    await waitFor(() =>
      expect(mocked.unlockLockBox).toHaveBeenCalledWith(PASSWORD)
    )
  })

  it('shows the time left and locks now', async () => {
    const user = userEvent.setup()
    render(
      <LockBoxVault
        vault={{
          setUp: true,
          unlockedUntil: Date.now() + 10 * 60_000,
          unlockMinutes: 15,
          secondStep: 'none',
          secondStepName: null,
        }}
      />
    )
    expect(screen.getByText(/locks again in 10 minutes/)).toBeInTheDocument()
    await user.selectOptions(screen.getByLabelText('Stay unlocked for'), '60')
    await waitFor(() =>
      expect(mocked.setLockBoxUnlockMinutes).toHaveBeenCalledWith(60)
    )
    await user.click(screen.getByRole('button', { name: 'Lock now' }))
    await waitFor(() => expect(mocked.lockLockBox).toHaveBeenCalled())
  })

  it('sets a new password with the recovery phrase', async () => {
    const user = userEvent.setup()
    render(
      <LockBoxVault
        vault={{
          setUp: true,
          unlockedUntil: null,
          unlockMinutes: 15,
          secondStep: 'none',
          secondStepName: null,
        }}
      />
    )
    await user.click(
      screen.getByRole('button', { name: 'Forgot the password?' })
    )
    await user.type(screen.getByLabelText('Recovery phrase'), WORDS.join(' '))
    const dialog = within(screen.getByRole('dialog'))
    await user.type(dialog.getByLabelText('Lock box password'), PASSWORD)
    await user.type(screen.getByLabelText('The password again'), PASSWORD)
    await user.click(
      screen.getByRole('button', { name: 'Set the new password' })
    )
    await waitFor(() =>
      expect(mocked.recoverLockBox).toHaveBeenCalledWith(
        WORDS.join(' '),
        PASSWORD
      )
    )
  })

  it('resets only after RESET is typed', async () => {
    const user = userEvent.setup()
    render(
      <LockBoxVault
        vault={{
          setUp: true,
          unlockedUntil: null,
          unlockMinutes: 15,
          secondStep: 'none',
          secondStepName: null,
        }}
      />
    )
    await user.click(screen.getByRole('button', { name: 'Reset the Lock box' }))
    const confirm = screen.getByRole('button', { name: 'Delete everything' })
    await user.type(screen.getByLabelText('Type RESET to confirm'), 'reset')
    expect(confirm).toBeDisabled()
    await user.clear(screen.getByLabelText('Type RESET to confirm'))
    await user.type(screen.getByLabelText('Type RESET to confirm'), 'RESET')
    await user.click(confirm)
    await waitFor(() =>
      expect(mocked.resetLockBox).toHaveBeenCalledWith('RESET')
    )
  })

  it('says what unlocking asks for after the password', () => {
    const { rerender } = render(
      <LockBoxVault
        vault={{
          setUp: true,
          unlockedUntil: null,
          unlockMinutes: 15,
          secondStep: 'phone',
          secondStepName: "Ada's phone",
        }}
      />
    )
    expect(
      screen.getByText(
        "After the password, approve on Ada's phone with its PIN."
      )
    ).toBeInTheDocument()
    rerender(
      <LockBoxVault
        vault={{
          setUp: true,
          unlockedUntil: null,
          unlockMinutes: 15,
          secondStep: 'none',
          secondStepName: null,
        }}
      />
    )
    expect(screen.getByText(/Pair a phone in Settings/)).toBeInTheDocument()
  })
})

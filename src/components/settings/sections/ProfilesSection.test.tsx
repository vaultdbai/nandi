import { beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/test-utils'
import type { ProfileInfo } from '@/lib/bindings'
import { ProfilesSection } from './ProfilesSection'

const state = vi.hoisted(() => ({
  profiles: { data: undefined as unknown, error: null as unknown },
  create: vi.fn(),
  open: vi.fn(),
  rename: vi.fn(),
  remove: vi.fn(),
}))

vi.mock('@/hooks/useProfiles', () => ({
  useProfiles: () => ({
    data: state.profiles.data,
    error: state.profiles.error,
    isPending: state.profiles.data === undefined && !state.profiles.error,
  }),
  useCreateProfile: () => ({ mutate: state.create, isPending: false }),
  useOpenProfile: () => ({ mutate: state.open, isPending: false }),
  useRenameProfile: () => ({ mutate: state.rename, isPending: false }),
  useRemoveProfile: () => ({ mutate: state.remove, isPending: false }),
}))

const profile = (over: Partial<ProfileInfo>): ProfileInfo => ({
  name: 'Default',
  path: 'C:\\Users\\me\\.nandi',
  lastUsed: null,
  isDefault: true,
  isCurrent: true,
  ...over,
})

describe('Settings â€º Profiles', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    state.profiles.error = null
    state.profiles.data = [
      profile({}),
      profile({
        name: 'Work',
        path: 'D:\\work-nandi',
        isDefault: false,
        isCurrent: false,
      }),
    ]
  })

  it('lists the profiles, marks this window and protects Default', async () => {
    render(<ProfilesSection />)
    expect(await screen.findByText('Work')).toBeInTheDocument()
    expect(screen.getByText('This window')).toBeInTheDocument()
    expect(screen.getByText('D:\\work-nandi')).toBeInTheDocument()
    // Only Work can be renamed or removed
    expect(screen.getAllByRole('button', { name: 'Rename' })).toHaveLength(1)
    expect(
      screen.getAllByRole('button', { name: 'Remove from list' })
    ).toHaveLength(1)
    // This window's own profile can't be opened again
    const opens = screen.getAllByRole('button', {
      name: 'Open in a new window',
    })
    expect(opens[0]).toBeDisabled()
    expect(opens[1]).toBeEnabled()
  })

  it('opens a profile in a new window', async () => {
    render(<ProfilesSection />)
    const opens = await screen.findAllByRole('button', {
      name: 'Open in a new window',
    })
    await userEvent.click(opens[1] as HTMLElement)
    expect(state.open.mock.calls[0]?.[0]).toBe('D:\\work-nandi')
  })

  it('creates a profile from a name and a folder', async () => {
    render(<ProfilesSection />)
    const create = await screen.findByRole('button', {
      name: 'Create profile',
    })
    expect(create).toBeDisabled()
    await userEvent.type(screen.getByLabelText('Name'), 'Art')
    await userEvent.type(screen.getByLabelText('Folder'), 'D:\\art')
    await userEvent.click(create)
    expect(state.create.mock.calls[0]?.[0]).toEqual({
      name: 'Art',
      path: 'D:\\art',
    })
  })

  it('renames a profile', async () => {
    render(<ProfilesSection />)
    await userEvent.click(await screen.findByRole('button', { name: 'Rename' }))
    const input = screen.getAllByRole('textbox', {
      name: 'Name',
    })[0] as HTMLElement
    await userEvent.clear(input)
    await userEvent.type(input, 'Job')
    await userEvent.click(screen.getByRole('button', { name: 'Save' }))
    await waitFor(() =>
      expect(state.rename.mock.calls[0]?.[0]).toEqual({
        path: 'D:\\work-nandi',
        name: 'Job',
      })
    )
  })

  it('removes a profile only after asking, and says the folder stays', async () => {
    render(<ProfilesSection />)
    await userEvent.click(
      await screen.findByRole('button', { name: 'Remove from list' })
    )
    expect(screen.getByText(/stay on this computer/)).toBeInTheDocument()
    expect(state.remove).not.toHaveBeenCalled()
    const buttons = screen.getAllByRole('button', { name: 'Remove from list' })
    await userEvent.click(buttons[buttons.length - 1] as HTMLElement)
    expect(state.remove.mock.calls[0]?.[0]).toBe('D:\\work-nandi')
  })

  it('says calmly that profiles need the desktop app when the list is unavailable', async () => {
    state.profiles.data = undefined
    state.profiles.error = new Error('Use the desktop app')
    render(<ProfilesSection />)
    expect(
      await screen.findByText(/managed in the Nandi desktop app/)
    ).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Create profile' })).toBeNull()
  })
})

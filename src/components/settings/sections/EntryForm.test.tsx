import { describe, expect, it } from 'vitest'
import userEvent from '@testing-library/user-event'
import { useState } from 'react'
import { render, screen } from '@/test/test-utils'
import { EntryForm } from './EntryForm'
import { emptyDraft, type EntryDraft } from './lock-box-model'

const AGENTS = [{ id: 'writer', name: 'Writer' }]

function Form({
  adding = true,
  initial = emptyDraft(),
}: {
  adding?: boolean
  initial?: EntryDraft
}) {
  const [draft, setDraft] = useState(initial)
  return (
    <EntryForm
      draft={draft}
      adding={adding}
      agents={AGENTS}
      onChange={patch => setDraft(current => ({ ...current, ...patch }))}
    />
  )
}

const labels = (...names: string[]) =>
  names.map(name => screen.queryByLabelText(name) !== null)

describe('the entry form', () => {
  it('starts as a login: title, username, password, website and notes', () => {
    render(<Form />)
    expect(labels('Title', 'Username', 'Password', 'Website', 'Notes')).toEqual(
      [true, true, true, true, true]
    )
    expect(
      labels('Name', 'Value', 'Sites', 'Private key', 'How Nandi adds it')
    ).toEqual([false, false, false, false, false])
    expect(screen.getByLabelText('Password')).toHaveAttribute(
      'type',
      'password'
    )
  })

  it('switches its fields with the kind', async () => {
    const user = userEvent.setup()
    render(<Form />)

    await user.selectOptions(screen.getByLabelText('Kind'), 'apiKey')
    expect(
      labels('Name', 'Value', 'Sites', 'Lock', 'How Nandi adds it')
    ).toEqual([true, true, true, true, true])
    expect(screen.getByText('Agents')).toBeInTheDocument()
    expect(screen.getByLabelText('Writer')).toBeInTheDocument()
    expect(labels('Title', 'Username', 'Password', 'Website', 'Notes')).toEqual(
      [false, false, false, false, false]
    )

    await user.selectOptions(screen.getByLabelText('Kind'), 'sshKey')
    expect(labels('Name', 'Private key', 'Notes')).toEqual([true, true, true])
    expect(labels('Sites', 'How Nandi adds it', 'Username')).toEqual([
      false,
      false,
      false,
    ])
    // A private key is many lines
    expect(screen.getByLabelText('Private key').tagName).toBe('TEXTAREA')

    await user.selectOptions(screen.getByLabelText('Kind'), 'note')
    expect(labels('Title', 'Notes')).toEqual([true, true])
    expect(labels('Name', 'Private key', 'Username')).toEqual([
      false,
      false,
      false,
    ])
    expect(screen.getByLabelText('Notes').tagName).toBe('TEXTAREA')

    await user.selectOptions(screen.getByLabelText('Kind'), 'login')
    expect(screen.getByLabelText('Password')).toBeInTheDocument()
  })

  it('keeps what was typed in a shared field when the kind changes', async () => {
    const user = userEvent.setup()
    render(<Form />)
    await user.selectOptions(screen.getByLabelText('Kind'), 'sshKey')
    await user.type(screen.getByLabelText('Name'), 'deploy')
    await user.selectOptions(screen.getByLabelText('Kind'), 'token')
    expect(screen.getByLabelText('Name')).toHaveValue('deploy')
  })

  it("can't change the kind of a saved entry, and a blank secret keeps it", () => {
    render(<Form adding={false} initial={emptyDraft('token')} />)
    expect(screen.getByLabelText('Kind')).toBeDisabled()
    expect(screen.getByLabelText('Value')).toHaveValue('')
    expect(
      screen.getByText('Leave blank to keep the saved value.')
    ).toBeInTheDocument()
  })

  it('says that a blank secret or notes keep what is saved', () => {
    render(<Form adding={false} initial={emptyDraft('login')} />)
    expect(
      screen.getAllByText('Leave blank to keep the saved value.')
    ).toHaveLength(2)
  })

  it('reveals the name, agents and lock level of a login only for HTTP basic', async () => {
    const user = userEvent.setup()
    render(<Form />)
    const toggle = screen.getByLabelText('Use for HTTP basic auth by agents')
    expect(toggle).not.toBeChecked()
    expect(labels('Name', 'Lock')).toEqual([false, false])
    expect(screen.queryByLabelText('Writer')).not.toBeInTheDocument()

    await user.click(toggle)
    expect(labels('Name', 'Lock', 'Writer')).toEqual([true, true, true])
    // The site is the login's own address: no separate sites field
    expect(labels('Website')).toEqual([true])
    expect(labels('Sites')).toEqual([false])

    await user.click(toggle)
    expect(labels('Name', 'Lock', 'Writer')).toEqual([false, false, false])
  })

  it('shows the site as the optional name of a login used for HTTP basic', () => {
    render(
      <Form
        initial={{ ...emptyDraft(), basic: true, url: 'Wiki.corp.example' }}
      />
    )
    expect(screen.getByLabelText('Name')).toHaveAttribute(
      'placeholder',
      'wiki.corp.example'
    )
    expect(
      screen.getByText(
        "Leave empty to use the site's address. Agents and registries pick it by this name."
      )
    ).toBeInTheDocument()
  })

  it('offers no HTTP basic toggle for other kinds', () => {
    render(<Form initial={emptyDraft('token')} />)
    expect(
      screen.queryByLabelText('Use for HTTP basic auth by agents')
    ).not.toBeInTheDocument()
  })

  it('shows a custom header only when asked for', async () => {
    const user = userEvent.setup()
    render(<Form initial={emptyDraft('token')} />)
    expect(screen.queryByLabelText('Header name')).not.toBeInTheDocument()
    await user.selectOptions(
      screen.getByLabelText('How Nandi adds it'),
      'custom'
    )
    expect(screen.getByLabelText('Header name')).toBeInTheDocument()
    expect(screen.getByLabelText('Text before the key')).toBeInTheDocument()
  })
})

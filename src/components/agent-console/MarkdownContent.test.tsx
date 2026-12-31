import { beforeEach, describe, expect, it } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen } from '@testing-library/react'
import { useNavigationStore } from '@/store/navigation-store'
import { MarkdownContent } from './MarkdownContent'

describe('MarkdownContent settings links', () => {
  beforeEach(() => {
    useNavigationStore.setState({ current: { kind: 'inbox' }, history: [] })
  })

  it('opens the Settings section a nandi://settings link names', async () => {
    const user = userEvent.setup()
    render(
      <MarkdownContent content="Pick it in [Appearance](nandi://settings/appearance)." />
    )
    await user.click(screen.getByRole('link', { name: 'Appearance' }))
    expect(useNavigationStore.getState().current).toEqual({
      kind: 'settings',
      section: 'appearance',
    })
  })

  it('opens nothing for a section that does not exist', async () => {
    const user = userEvent.setup()
    render(<MarkdownContent content="[Elsewhere](nandi://settings/nope)" />)
    await user.click(screen.getByRole('link', { name: 'Elsewhere' }))
    expect(useNavigationStore.getState().current).toEqual({ kind: 'inbox' })
  })
})

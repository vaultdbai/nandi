import { useContext } from 'react'
import { act, render, screen } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ThemeProviderContext } from '@/lib/theme-context'
import { ThemeProvider } from './ThemeProvider'

const saved = vi.hoisted(() => ({
  preferences: { theme: 'light', palette: null, language: null } as {
    theme: string
    palette: string | null
    language: string | null
  },
  initializeLanguage: vi.fn(),
  current: 'en',
}))

vi.mock('@/i18n/config', () => ({
  default: {
    get language() {
      return saved.current
    },
  },
}))
vi.mock('@/i18n/language-init', () => ({
  initializeLanguage: saved.initializeLanguage,
}))

vi.mock('@/services/preferences', () => ({
  usePreferences: () => ({ data: saved.preferences }),
}))
vi.mock('@/hooks/useWindowIconEffect', () => ({
  useWindowIconEffect: () => undefined,
}))

function Reader() {
  const { theme, setTheme } = useContext(ThemeProviderContext)
  return (
    <>
      <p data-testid="theme">{theme}</p>
      <button onClick={() => setTheme('system')}>pick system</button>
    </>
  )
}

const mount = () =>
  render(
    <ThemeProvider>
      <Reader />
    </ThemeProvider>
  )

describe('ThemeProvider and the saved preferences', () => {
  beforeEach(() => {
    localStorage.clear()
    saved.preferences = { theme: 'light', palette: null, language: null }
    saved.current = 'en'
    saved.initializeLanguage.mockClear()
  })

  it('takes the saved theme when it loads', () => {
    mount()
    expect(screen.getByTestId('theme')).toHaveTextContent('light')
    expect(document.documentElement).toHaveClass('light')
  })

  it('follows a change to the saved theme, as when Nandi changes it from the chat', () => {
    const { rerender } = mount()
    expect(screen.getByTestId('theme')).toHaveTextContent('light')

    saved.preferences = { theme: 'dark', palette: null, language: null }
    rerender(
      <ThemeProvider>
        <Reader />
      </ThemeProvider>
    )
    expect(screen.getByTestId('theme')).toHaveTextContent('dark')
    expect(document.documentElement).toHaveClass('dark')
  })

  it('does not undo a theme picked here when something else re-renders it', () => {
    const { rerender } = mount()
    act(() => screen.getByText('pick system').click())
    expect(screen.getByTestId('theme')).toHaveTextContent('system')

    rerender(
      <ThemeProvider>
        <Reader />
      </ThemeProvider>
    )
    expect(screen.getByTestId('theme')).toHaveTextContent('system')
  })

  it('applies a language saved from the chat, and leaves one already showing', () => {
    const { rerender } = mount()
    saved.initializeLanguage.mockClear()

    saved.preferences = { theme: 'light', palette: null, language: 'fr' }
    rerender(
      <ThemeProvider>
        <Reader />
      </ThemeProvider>
    )
    expect(saved.initializeLanguage).toHaveBeenCalledWith('fr')

    // Picked in Settings: it is showing already
    saved.initializeLanguage.mockClear()
    saved.current = 'ja'
    saved.preferences = { theme: 'light', palette: null, language: 'ja' }
    rerender(
      <ThemeProvider>
        <Reader />
      </ThemeProvider>
    )
    expect(saved.initializeLanguage).not.toHaveBeenCalled()
  })
})

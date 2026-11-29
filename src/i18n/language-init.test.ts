import { beforeEach, describe, expect, it, vi } from 'vitest'

const getSystemLocale = vi.fn<() => Promise<string | null>>()
vi.mock('@/lib/system-locale', () => ({
  getSystemLocale: () => getSystemLocale(),
}))

import i18n from './config'
import { initializeLanguage } from './language-init'

describe('initializeLanguage', () => {
  beforeEach(async () => {
    getSystemLocale.mockReset()
    await i18n.changeLanguage('en')
  })

  it('follows the computer language on a fresh install (no saved language)', async () => {
    getSystemLocale.mockResolvedValue('fr-FR')
    await initializeLanguage(null)
    expect(i18n.language).toBe('fr')
  })

  it('falls back to English when the computer language is not supported', async () => {
    await i18n.changeLanguage('ja')
    getSystemLocale.mockResolvedValue('de-DE')
    await initializeLanguage(null)
    expect(i18n.language).toBe('en')
  })

  it('falls back to English when the locale cannot be read', async () => {
    await i18n.changeLanguage('ja')
    getSystemLocale.mockRejectedValue(new Error('not allowed'))
    await initializeLanguage(null)
    expect(i18n.language).toBe('en')
  })

  it('keeps a saved language over the computer language', async () => {
    getSystemLocale.mockResolvedValue('fr-FR')
    await initializeLanguage('ja')
    expect(i18n.language).toBe('ja')
  })
})

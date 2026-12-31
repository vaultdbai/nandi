import { describe, expect, it } from 'vitest'
import {
  MAX_REASON_CHARS,
  parseSettingsChange,
  settingsChangeSection,
} from './settings-change-model'

describe('parseSettingsChange', () => {
  it("reads Nandi's before and after, in the card's field order", () => {
    expect(
      parseSettingsChange('settings_change', {
        section: 'appearance',
        changes: { theme: 'light' },
        before: { palette: null, theme: 'system' },
        after: { palette: 'aurora', theme: 'dark' },
      })
    ).toEqual({
      section: 'appearance',
      fields: [
        { field: 'theme', before: 'system', after: 'dark' },
        { field: 'palette', before: null, after: 'aurora' },
      ],
      reason: '',
    })
  })

  it('shows numbers and ignores fields it does not know', () => {
    const change = parseSettingsChange('settings_change', {
      section: 'budget',
      before: { runTokens: 5_000_000 },
      after: { runTokens: 1_000_000, secretRef: 'nandi.llm.openai' },
    })
    expect(change?.fields).toEqual([
      { field: 'runTokens', before: 5_000_000, after: 1_000_000 },
    ])
  })

  it('has nothing to show for another tool, or a card with no after', () => {
    expect(parseSettingsChange('write_file', { after: { theme: 'x' } })).toBe(
      null
    )
    expect(
      parseSettingsChange('settings_change', { section: 'models', after: {} })
    ).toBe(null)
    expect(parseSettingsChange('settings_change', 'nope')).toBe(null)
  })

  it('names the section only for a settings change', () => {
    expect(
      settingsChangeSection('settings_change', { section: 'models' })
    ).toBe('models')
    expect(settingsChangeSection('shell', { section: 'models' })).toBe('')
  })

  it("keeps Nandi's reason to one capped line", () => {
    const change = parseSettingsChange('settings_change', {
      section: 'appearance',
      reason: `First line
${'x'.repeat(400)}`,
      after: { theme: 'dark' },
    })
    expect(change?.reason.startsWith('First line xxx')).toBe(true)
    expect(change?.reason.length).toBe(MAX_REASON_CHARS + 1)
    expect(change?.reason.endsWith('…')).toBe(true)
  })
})

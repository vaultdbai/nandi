import { beforeEach, describe, expect, it } from 'vitest'
import { useNavigationStore } from '@/store/navigation-store'
import {
  isSettingsSection,
  openSettings,
  settingsLinkSection,
} from './settings-nav'

describe('openSettings', () => {
  beforeEach(() => {
    useNavigationStore.setState({ current: { kind: 'inbox' }, history: [] })
  })

  it('opens the Settings page on a section, with options', () => {
    openSettings('logs', { logTab: 'egress' })
    expect(useNavigationStore.getState().current).toEqual({
      kind: 'settings',
      section: 'logs',
      logTab: 'egress',
    })
    openSettings('models', { focus: 'anthropic' })
    expect(useNavigationStore.getState().current).toEqual({
      kind: 'settings',
      section: 'models',
      focus: 'anthropic',
    })
  })

  it('leaves the section to the page when none is given', () => {
    openSettings()
    expect(useNavigationStore.getState().current).toEqual({ kind: 'settings' })
  })

  it('knows its sections', () => {
    expect(isSettingsSection('cloud')).toBe(true)
    expect(isSettingsSection('email')).toBe(true)
    expect(isSettingsSection('workspace')).toBe(false)
    expect(isSettingsSection('access')).toBe(true)
    expect(isSettingsSection('identity')).toBe(false)
    expect(isSettingsSection(3)).toBe(false)
  })
})

describe('settingsLinkSection', () => {
  it('names the section of a nandi://settings link, and only a known one', () => {
    expect(settingsLinkSection('nandi://settings/appearance')).toBe(
      'appearance'
    )
    expect(settingsLinkSection('nandi://settings/lockBox')).toBe('lockBox')
    expect(settingsLinkSection('nandi://settings/nope')).toBeNull()
    expect(settingsLinkSection('nandi://settings/')).toBeNull()
    expect(settingsLinkSection('nandi://settings/appearance/x')).toBeNull()
    expect(settingsLinkSection('nandi://request/appearance')).toBeNull()
    expect(settingsLinkSection('https://nandi://settings/models')).toBeNull()
  })
})

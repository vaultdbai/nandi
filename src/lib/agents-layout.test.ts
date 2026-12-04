import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  DEFAULT_AGENTS_LAYOUT,
  loadAgentsLayout,
  parseAgentsLayout,
  saveAgentsLayout,
} from './agents-layout'

describe('agents layout', () => {
  afterEach(() => {
    localStorage.clear()
    vi.restoreAllMocks()
  })

  it('shows tiles until the viewer picks the list', () => {
    expect(DEFAULT_AGENTS_LAYOUT).toBe('tiles')
    expect(loadAgentsLayout()).toBe('tiles')
  })

  it('remembers the choice', () => {
    saveAgentsLayout('list')
    expect(loadAgentsLayout()).toBe('list')
    saveAgentsLayout('tiles')
    expect(loadAgentsLayout()).toBe('tiles')
  })

  it('falls back to the default for anything else', () => {
    expect(parseAgentsLayout('grid')).toBe('tiles')
    expect(parseAgentsLayout(null)).toBe('tiles')
    expect(parseAgentsLayout(3)).toBe('tiles')
    expect(parseAgentsLayout('list')).toBe('list')
  })

  it('works without storage', () => {
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('blocked')
    })
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('blocked')
    })
    expect(loadAgentsLayout()).toBe('tiles')
    expect(() => saveAgentsLayout('list')).not.toThrow()
  })
})

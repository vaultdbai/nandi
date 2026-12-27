import { act, renderHook } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { isWindowActive, useWindowActive } from './useWindowActive'

function setState(visible: boolean, focused: boolean) {
  Object.defineProperty(document, 'visibilityState', {
    configurable: true,
    get: () => (visible ? 'visible' : 'hidden'),
  })
  vi.spyOn(document, 'hasFocus').mockReturnValue(focused)
}

describe('useWindowActive', () => {
  afterEach(() => {
    vi.restoreAllMocks()
    Reflect.deleteProperty(document, 'visibilityState')
  })

  it('is active only when visible and focused', () => {
    setState(true, true)
    expect(isWindowActive()).toBe(true)
    setState(true, false)
    expect(isWindowActive()).toBe(false)
    setState(false, true)
    expect(isWindowActive()).toBe(false)
  })

  it('follows blur, focus and visibility changes', () => {
    setState(true, true)
    const { result } = renderHook(() => useWindowActive())
    expect(result.current).toBe(true)

    act(() => {
      setState(true, false)
      window.dispatchEvent(new Event('blur'))
    })
    expect(result.current).toBe(false)

    act(() => {
      setState(true, true)
      window.dispatchEvent(new Event('focus'))
    })
    expect(result.current).toBe(true)

    act(() => {
      setState(false, true)
      document.dispatchEvent(new Event('visibilitychange'))
    })
    expect(result.current).toBe(false)
  })
})

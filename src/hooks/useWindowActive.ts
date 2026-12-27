import { useEffect, useState } from 'react'

/** Visible and in front: a minimised or background window isn't looking */
export function isWindowActive(): boolean {
  return document.visibilityState === 'visible' && document.hasFocus()
}

/**
 * Whether the window is active, kept live. Polls that start processes
 * (the machine checklist) pause while it isn't: TanStack only pauses for a
 * hidden document, not for a window behind other windows.
 */
export function useWindowActive(): boolean {
  const [active, setActive] = useState(isWindowActive)
  useEffect(() => {
    const update = () => setActive(isWindowActive())
    window.addEventListener('focus', update)
    window.addEventListener('blur', update)
    document.addEventListener('visibilitychange', update)
    return () => {
      window.removeEventListener('focus', update)
      window.removeEventListener('blur', update)
      document.removeEventListener('visibilitychange', update)
    }
  }, [])
  return active
}

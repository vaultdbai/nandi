/**
 * How the Agents screen lays agents out: a list of rows or tiles like the
 * Library. Kept on this computer, per viewer (localStorage), so each
 * browser or window remembers its own choice.
 */

export const AGENTS_LAYOUTS = ['tiles', 'list'] as const
export type AgentsLayout = (typeof AGENTS_LAYOUTS)[number]

export const DEFAULT_AGENTS_LAYOUT: AgentsLayout = 'tiles'

const STORAGE_KEY = 'agents-layout'

/** `value` if it is a layout, else the default */
export function parseAgentsLayout(value: unknown): AgentsLayout {
  return (
    AGENTS_LAYOUTS.find(layout => layout === value) ?? DEFAULT_AGENTS_LAYOUT
  )
}

export function loadAgentsLayout(): AgentsLayout {
  try {
    return parseAgentsLayout(localStorage.getItem(STORAGE_KEY))
  } catch {
    return DEFAULT_AGENTS_LAYOUT
  }
}

export function saveAgentsLayout(layout: AgentsLayout) {
  try {
    localStorage.setItem(STORAGE_KEY, layout)
  } catch {
    // Private windows and blocked storage: it holds until the page closes
  }
}

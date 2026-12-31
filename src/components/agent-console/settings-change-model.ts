/**
 * A settings change Nandi asks for in the chat (`settings_change`,
 * `services/settings_chat`): what the approval card shows. Pure.
 *
 * Rust writes `before` and `after` on the card from the settings as they
 * are and as they would be, never the model, so this reads only those.
 */

/** The agent tool that asks to change a setting */
export const SETTINGS_CHANGE_TOOL = 'settings_change'

/** The fields a change may name, in the order the card shows them */
export const SETTINGS_FIELDS = [
  'theme',
  'palette',
  'language',
  'defaultModel',
  'runTokens',
  'treeTokens',
] as const

export type SettingsField = (typeof SETTINGS_FIELDS)[number]

export interface SettingsFieldChange {
  field: SettingsField
  /** `null`: not set (the default) */
  before: string | number | null
  after: string | number | null
}

export interface SettingsChange {
  section: string
  fields: SettingsFieldChange[]
  /** Nandi's own words for why, one line, capped; '' when it gave none */
  reason: string
}

/** The most of Nandi's reason a card shows */
export const MAX_REASON_CHARS = 200

function oneLine(value: unknown): string {
  if (typeof value !== 'string') return ''
  const text = value.replace(/\s+/g, ' ').trim()
  return text.length > MAX_REASON_CHARS
    ? `${text.slice(0, MAX_REASON_CHARS)}…`
    : text
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function scalar(value: unknown): string | number | null {
  if (typeof value === 'number' && Number.isFinite(value)) return value
  if (typeof value === 'string' && value.trim()) return value.trim()
  return null
}

/** The section named on a `settings_change` card, if it is one */
export function settingsChangeSection(tool: string, args: unknown): string {
  if (tool !== SETTINGS_CHANGE_TOOL || !isRecord(args)) return ''
  return typeof args.section === 'string' ? args.section.trim() : ''
}

/**
 * The fields a `settings_change` approval would change, each before and
 * after, or `null` for another tool or a card with nothing to show
 */
export function parseSettingsChange(
  tool: string,
  args: unknown
): SettingsChange | null {
  if (tool !== SETTINGS_CHANGE_TOOL || !isRecord(args)) return null
  if (!isRecord(args.after)) return null
  const before = isRecord(args.before) ? args.before : {}
  const after = args.after
  const fields = SETTINGS_FIELDS.filter(field => field in after).map(field => ({
    field,
    before: scalar(before[field]),
    after: scalar(after[field]),
  }))
  return fields.length > 0
    ? {
        section: settingsChangeSection(tool, args),
        fields,
        reason: oneLine(args.reason),
      }
    : null
}

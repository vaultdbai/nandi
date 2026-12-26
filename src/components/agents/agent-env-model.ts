/**
 * An agent's own environment variables (`env:` in agent.md), as the person
 * edits them: name/value rows. Mirrors the shape rules of
 * `domain::agent::container_env`: names `[A-Z_][A-Z0-9_]*`, at most 32,
 * values up to 1024 characters. The backend alone refuses secrets, Nandi's
 * own variables and TLS settings, and says why when saving.
 */

export const MAX_ENV_VARS = 32
export const MAX_ENV_VALUE_CHARS = 1_024
const MAX_ENV_NAME_CHARS = 128

export interface EnvRow {
  name: string
  value: string
}

export interface CheckedEnv {
  /** The rows that count, NAME to value, once the draft is valid */
  env: Record<string, string>
  /** One `agentPage.env.errors.*` key (or null) per row, by position */
  rowErrors: (string | null)[]
  /** An `agentPage.env.errors.*` key for the list as a whole, or null */
  error: string | null
}

/**
 * Why a name can't be used, as an `agentPage.env.errors.*` key. Only the
 * shape is checked here. Whether a name is a secret, Nandi's own or a TLS
 * setting is the backend's call (`container_env`): saving shows its message,
 * which points to the Lock box, so the lists live in one place.
 */
function nameError(name: string): string | null {
  if (name.length > MAX_ENV_NAME_CHARS || !/^[A-Z_][A-Z0-9_]*$/.test(name))
    return 'agentPage.env.errors.name'
  return null
}

/** Rows that are entirely blank are ignored, like an unfilled form line */
const isBlank = (row: EnvRow) => !row.name.trim() && !row.value

export function checkEnvRows(rows: readonly EnvRow[]): CheckedEnv {
  const env: Record<string, string> = {}
  const seen = new Set<string>()
  const rowErrors = rows.map((row): string | null => {
    if (isBlank(row)) return null
    const name = row.name.trim()
    if (!name) return 'agentPage.env.errors.nameRequired'
    const bad = nameError(name)
    if (bad) return bad
    if (seen.has(name)) return 'agentPage.env.errors.duplicate'
    seen.add(name)
    if ([...row.value].length > MAX_ENV_VALUE_CHARS)
      return 'agentPage.env.errors.valueLong'
    env[name] = row.value
    return null
  })
  const error =
    Object.keys(env).length > MAX_ENV_VARS
      ? 'agentPage.env.errors.tooMany'
      : null
  return { env, rowErrors, error }
}

/** The editor's rows for a saved `env` map, by name */
export function envToRows(env: Record<string, string>): EnvRow[] {
  return Object.keys(env)
    .sort()
    .map(name => ({ name, value: env[name] ?? '' }))
}

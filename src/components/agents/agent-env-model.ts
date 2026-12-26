/**
 * An agent's own environment variables (`env:` in agent.md), as the person
 * edits them: name/value rows. Mirrors `domain::agent::container_env`, which
 * decides: names `[A-Z_][A-Z0-9_]*`, at most 32, values up to 1024
 * characters, and no secrets (those go in the Lock box) or variables Nandi
 * sets itself.
 */

export const MAX_ENV_VARS = 32
export const MAX_ENV_VALUE_CHARS = 1_024
const MAX_ENV_NAME_CHARS = 128

export interface EnvRow {
  name: string
  value: string
}

/** Set by Nandi in every container, in any case */
const NANDI_OWNED = [
  'HOME',
  'USER',
  'HTTP_PROXY',
  'HTTPS_PROXY',
  'NO_PROXY',
  'ALL_PROXY',
]

/** Cloud and model-provider variables: credentials, or routing past Nandi */
const REFUSED_PREFIXES = [
  'NANDI_',
  'AWS_',
  'ANTHROPIC_',
  'OPENAI_',
  'GEMINI_',
  'GOOGLE_API',
  'DEEPSEEK_',
  'MISTRAL_',
  'COHERE_',
  'GROQ_',
  'LITELLM_',
  'AZURE_OPENAI_',
]

const SECRET_PARTS = [
  'KEY',
  'KEYS',
  'TOKEN',
  'TOKENS',
  'SECRET',
  'SECRETS',
  'PASSWORD',
  'PASSWD',
  'CREDENTIAL',
  'CREDENTIALS',
  'APIKEY',
]

export interface CheckedEnv {
  /** The rows that count, NAME to value, once the draft is valid */
  env: Record<string, string>
  /** One `agentPage.env.errors.*` key (or null) per row, by position */
  rowErrors: (string | null)[]
  /** An `agentPage.env.errors.*` key for the list as a whole, or null */
  error: string | null
}

/** Why a name can't be used, as an `agentPage.env.errors.*` key */
function nameError(name: string): string | null {
  const upper = name.toUpperCase()
  if (
    NANDI_OWNED.includes(upper) ||
    REFUSED_PREFIXES.some(prefix => upper.startsWith(prefix))
  )
    return 'agentPage.env.errors.reserved'
  if (upper.split('_').some(part => SECRET_PARTS.includes(part)))
    return 'agentPage.env.errors.secret'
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

/**
 * Library › Connectors › Add MCP server: the form, the tools the person
 * confirms and the input Rust gets (`connectors/any_mcp.rs`). Rust plans,
 * pins and checks everything again; this only shapes the form. Pure.
 *
 * Tools: the server's `readOnlyHint` pre-ticks "Only reads". The person
 * confirms each one; anything not ticked, and any tool the server adds
 * later, counts as write and asks on every call.
 */

import type {
  DiscoveredTool,
  McpServerCheck,
  McpServerInput,
  PackageInfo,
  PackageTool,
  SecretField,
} from '@/lib/bindings'

export interface SecretRow {
  name: string
  value: string
  /** The value is in Claude Code's settings: kept until review moves it */
  imported: boolean
}

export interface ServerForm {
  name: string
  server: 'url' | 'command'
  url: string
  command: string
  /** One per line, or separated by commas */
  hosts: string
  env: SecretRow[]
  headers: SecretRow[]
  oauth: boolean
  importKey: string | null
}

export const EMPTY_SERVER_FORM: ServerForm = {
  name: '',
  server: 'url',
  url: '',
  command: '',
  hosts: '',
  env: [],
  headers: [],
  oauth: false,
  importKey: null,
}

/** The tool choices: name → only reads (ticked) */
export type ToolChoices = Record<string, boolean>

export function splitList(text: string): string[] {
  return text
    .split(/[\s,]+/)
    .map(item => item.trim())
    .filter(Boolean)
}

function fields(rows: SecretRow[]): SecretField[] {
  return rows
    .filter(row => row.name.trim())
    .map(row => ({
      name: row.name.trim(),
      // Imported and untouched: Rust reads it from the file at review
      value: row.value === '' ? null : row.value,
    }))
}

/** The form for a found server's review, or a new one */
export function formFrom(review: McpServerInput | null): ServerForm {
  if (!review) return EMPTY_SERVER_FORM
  const importKey = review.importKey ?? null
  const rows = (list: SecretField[] | undefined) =>
    (list ?? []).map(field => ({
      name: field.name,
      value: '',
      // Empty keeps the saved value (Claude Code's, or the keychain's)
      imported: true,
    }))
  return {
    name: review.name,
    server: review.url ? 'url' : 'command',
    url: review.url ?? '',
    command: review.command ?? '',
    hosts: (review.hosts ?? []).join('\n'),
    env: rows(review.env),
    headers: rows(review.headers),
    oauth: review.oauth ?? false,
    importKey,
  }
}

/** What's missing before Check can run, as a locale key */
export function formProblem(form: ServerForm): string | null {
  if (!form.name.trim()) return 'addServer.needName'
  if (form.server === 'url' && !form.url.trim()) return 'addServer.needUrl'
  if (form.server === 'command' && !form.command.trim())
    return 'addServer.needCommand'
  return null
}

/** The tools as the dialog first shows them: read where the server says so */
export function suggestedChoices(tools: DiscoveredTool[]): ToolChoices {
  return Object.fromEntries(tools.map(tool => [tool.name, tool.readOnlyHint]))
}

export function confirmedTools(
  tools: DiscoveredTool[],
  choices: ToolChoices
): PackageTool[] {
  return tools.map(tool => ({
    name: tool.name,
    description: tool.description,
    access: choices[tool.name] ? 'read' : 'write',
  }))
}

export function serverInput(
  form: ServerForm,
  check: McpServerCheck | null,
  choices: ToolChoices
): McpServerInput {
  const isUrl = form.server === 'url'
  return {
    id: check?.id ?? null,
    name: form.name.trim(),
    description: '',
    command: isUrl ? null : form.command.trim(),
    url: isUrl ? form.url.trim() : null,
    hosts: splitList(form.hosts),
    env: isUrl ? [] : fields(form.env),
    headers: isUrl ? fields(form.headers) : [],
    oauth: isUrl && form.oauth,
    tools: check ? confirmedTools(check.tools, choices) : [],
    importKey: form.importKey,
  }
}

/** The dialog for an added server: check its tools again (after a sign-in) */
export function reviewOfInstalled(
  id: string,
  name: string,
  pkg: PackageInfo
): McpServerInput {
  const isUrl = pkg.runs.startsWith('https://')
  const names = (list: string[]) => list.map(n => ({ name: n, value: null }))
  return {
    id,
    name,
    description: '',
    command: isUrl ? null : pkg.runs,
    url: isUrl ? pkg.runs : null,
    hosts: pkg.hosts,
    env: names(pkg.env),
    headers: names(pkg.headers),
    oauth: pkg.auth.kind === 'oauth',
    tools: [],
    importKey: null,
  }
}

/** Add stays off for a server that needs this computer */
export function canAdd(check: McpServerCheck | null): boolean {
  return check !== null && check.needsThisComputer === null
}

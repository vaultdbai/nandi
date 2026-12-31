/** `nandi://run/<run id>/files/<name>`: a file in a run's own folder */
const RUN_FILE_LINK = /^nandi:\/\/run\/([A-Za-z0-9_-]{1,64})\/files\/(.+)$/

export interface RunFileLink {
  runId: string
  /** Path inside the run's folder */
  name: string
}

/**
 * The run and file a link names, or `null` for anything else. The name is a
 * plain relative path: no `..`, no absolute or backslash parts.
 */
export function parseRunFileLink(href: string): RunFileLink | null {
  const match = RUN_FILE_LINK.exec(href.trim())
  if (!match) return null
  let name: string
  try {
    name = decodeURIComponent(match[2] ?? '')
  } catch {
    return null
  }
  const parts = name.split('/')
  const plain =
    name !== '' &&
    !name.includes('\\') &&
    !name.includes('\0') &&
    parts.every(part => part !== '' && part !== '.' && part !== '..')
  return plain ? { runId: match[1] ?? '', name } : null
}

export function isPageFile(name: string): boolean {
  return /\.(html?|svg)$/i.test(name)
}

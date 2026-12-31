import { client } from '@/lib/client'
import { isPageFile } from '@/lib/run-file-link'

/**
 * Opens a file in a run's own folder: a web page or SVG in its agent's
 * browser through the pages route (strict policy, its allowed sites), any
 * other file with the app's safe open. `missing`: no such run or file.
 * `error`: Nandi's plain reason (the agent has no browser allowed, ...).
 */
export async function openRunOutput(
  runId: string,
  name: string,
  agentId: string
): Promise<
  { status: 'opened' | 'missing' } | { status: 'error'; error: string }
> {
  const listed = await client.listRunFiles(runId, agentId)
  if (listed.status === 'error') return { status: 'missing' }
  const { files } = listed.data
  if (!files.some(file => file.name === name)) return { status: 'missing' }
  if (isPageFile(name)) {
    const url = await client.runFilePageUrl(agentId, runId, name)
    if (url.status === 'error' || url.data === null) {
      return { status: 'missing' }
    }
    const opened = await client.openAgentPage(agentId, url.data)
    return opened.status === 'error'
      ? { status: 'error', error: String(opened.error) }
      : { status: 'opened' }
  }
  const opened = await client.openRunFile(runId, `runs/${runId}/${name}`, false)
  return opened.status === 'error'
    ? { status: 'error', error: String(opened.error) }
    : { status: 'opened' }
}

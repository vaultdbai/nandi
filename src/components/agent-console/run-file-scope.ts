import { createContext } from 'react'

/**
 * The runs of the conversation on screen and its agent: a
 * `nandi://run/<id>/files/<name>` link shows as a file only for one of these
 * runs (text an agent echoed can't point at another run's or agent's files)
 */
export interface RunFileScope {
  agentId: string
  runIds: ReadonlySet<string>
}

export const RunFileScopeContext = createContext<RunFileScope | null>(null)

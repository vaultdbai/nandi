import { useContext, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FileText } from 'lucide-react'
import { openRunOutput } from '@/lib/open-run-output'
import { cn } from '@/lib/utils'
import { RunFileScopeContext } from './run-file-scope'

/** `report` and `.html`: a long name is cut in the middle, never the extension */
function splitExtension(name: string): [string, string] {
  const base = name.slice(name.lastIndexOf('/') + 1)
  const dot = base.lastIndexOf('.')
  return dot > 0 ? [base.slice(0, dot), base.slice(dot)] : [base, '']
}

/**
 * A file a run made, linked in chat as `nandi://run/<id>/files/<name>`.
 * Only a run of the conversation on screen (and its agent) is a file: any
 * other link stays plain text. Click opens it (a web page in the agent's own
 * browser); an unknown file says so calmly.
 */
export function RunFileChip({
  runId,
  name,
}: {
  runId: string
  name: string
}) {
  const { t } = useTranslation()
  const scope = useContext(RunFileScopeContext)
  const [problem, setProblem] = useState<string | null>(null)
  const [stem, extension] = splitExtension(name)

  if (!scope?.runIds.has(runId)) {
    return (
      <span className="text-muted-foreground" dir="ltr">
        {name}
      </span>
    )
  }

  const open = async () => {
    const result = await openRunOutput(runId, name, scope.agentId)
    if (result.status === 'missing') setProblem(t('runDetail.outputs.notFound'))
    else if (result.status === 'error') setProblem(result.error)
    else setProblem(null)
  }

  return (
    <span className="inline-flex flex-col align-middle">
      <button
        type="button"
        title={name}
        onClick={() => void open()}
        className={cn(
          'inline-flex max-w-56 items-center gap-1.5 rounded-md border bg-muted/50 px-2 py-1 text-xs text-foreground',
          'hover:bg-accent'
        )}
      >
        <FileText
          aria-hidden
          className="size-3.5 shrink-0 text-muted-foreground"
        />
        <span className="inline-flex min-w-0" dir="ltr">
          <span className="truncate">{stem}</span>
          <span className="shrink-0">{extension}</span>
        </span>
      </button>
      {problem && (
        <span role="status" className="text-xs text-muted-foreground">
          {problem}
        </span>
      )}
    </span>
  )
}

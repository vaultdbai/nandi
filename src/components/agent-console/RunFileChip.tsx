import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FileText } from 'lucide-react'
import { openRunOutput } from '@/lib/open-run-output'
import { cn } from '@/lib/utils'

/**
 * A file a run made, linked in chat as `nandi://run/<id>/files/<name>`.
 * Click opens it (a web page in the agent's own browser); an unknown run or
 * file says so calmly.
 */
export function RunFileChip({
  runId,
  name,
}: {
  runId: string
  name: string
}) {
  const { t } = useTranslation()
  const [problem, setProblem] = useState<string | null>(null)

  const open = async () => {
    const result = await openRunOutput(runId, name)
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
        <span className="truncate" dir="ltr">
          {name}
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

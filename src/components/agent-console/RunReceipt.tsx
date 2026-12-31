import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { ChevronRight } from 'lucide-react'
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from '@/components/ui/collapsible'
import { useRunDetail } from '@/hooks/useSnapshots'
import { client } from '@/lib/client'
import { cn } from '@/lib/utils'
import { useNavigationStore } from '@/store/navigation-store'
import { RunFileChip } from './RunFileChip'
import { buildReceipt } from './run-receipt-model'

/**
 * What a finished run left, under its last message in a live chat: how it
 * ended, the files in its folder, the approvals decided in it and a link
 * to its page. Collapsed when there is nothing notable. Shows nothing
 * until the run is over.
 */
export function RunReceipt({
  runId,
  agentId,
}: {
  runId: string
  agentId: string
}) {
  const { t } = useTranslation()
  const navigate = useNavigationStore(state => state.navigate)
  const { data: detail } = useRunDetail(runId)
  const finished = detail?.run.status
  const outputs = useQuery({
    queryKey: ['runs', runId, 'outputs'],
    queryFn: async () => {
      const result = await client.listRunFiles(runId, agentId)
      return result.status === 'ok' ? result.data.files : []
    },
    enabled:
      finished === 'completed' ||
      finished === 'failed' ||
      finished === 'cancelled',
  }).data
  const receipt = detail
    ? buildReceipt(
        detail,
        (outputs ?? []).map(file => file.name)
      )
    : null
  if (!receipt) return null

  return (
    <Collapsible
      defaultOpen={receipt.notable}
      data-testid="run-receipt"
      className="ms-12 rounded-lg border bg-muted/30 px-3 py-2 text-xs"
    >
      <div className="flex items-center gap-2">
        <CollapsibleTrigger
          className="group flex items-center gap-1 text-muted-foreground hover:text-foreground"
          aria-label={t(`chat.receipt.${receipt.status}`)}
        >
          <ChevronRight
            aria-hidden
            className="size-3.5 transition-transform group-data-[state=open]:rotate-90 rtl:rotate-180"
          />
          <span
            className={cn(
              'font-medium',
              receipt.status === 'failed' ? 'text-destructive' : 'text-foreground'
            )}
          >
            {t(`chat.receipt.${receipt.status}`)}
          </span>
        </CollapsibleTrigger>
        <button
          type="button"
          className="ms-auto text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
          onClick={() => navigate({ kind: 'run', agentId, runId })}
        >
          {t('chat.receipt.details')}
        </button>
      </div>
      <CollapsibleContent className="mt-2 flex flex-col gap-2">
        {receipt.files.length > 0 && (
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-muted-foreground">
              {t('chat.receipt.files')}
            </span>
            {receipt.files.map(name => (
              <RunFileChip key={name} runId={runId} name={name} />
            ))}
          </div>
        )}
        {receipt.approvals > 0 && (
          <p className="flex items-center gap-2 text-muted-foreground">
            {t('chat.receipt.approvals', { count: receipt.approvals })}
          </p>
        )}
      </CollapsibleContent>
    </Collapsible>
  )
}

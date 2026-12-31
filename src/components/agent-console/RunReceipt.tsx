import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { ChevronRight } from 'lucide-react'
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from '@/components/ui/collapsible'
import { client } from '@/lib/client'
import { cn } from '@/lib/utils'
import { useNavigationStore } from '@/store/navigation-store'
import { RunFileChip } from './RunFileChip'
import { buildReceipt } from './run-receipt-model'

/** Looked up once, on open: a finished run's record doesn't change */
const LOOKUP = {
  staleTime: 5 * 60_000,
  refetchOnWindowFocus: false,
} as const

/**
 * What a finished run left, under its last message in a live chat: how it
 * ended, the files in its folder, the approvals decided in it and a link
 * to its page. Collapsed by default, and it looks nothing up until opened:
 * the closed row costs no calls. `failed` comes from the message list.
 */
export function RunReceipt({
  runId,
  agentId,
  failed,
}: {
  runId: string
  agentId: string
  failed: boolean
}) {
  const { t } = useTranslation()
  const navigate = useNavigationStore(state => state.navigate)
  const [open, setOpen] = useState(failed)
  const detail = useQuery({
    queryKey: ['runReceipt', runId, 'detail'],
    queryFn: async () => {
      const result = await client.getRunDetail(runId)
      return result.status === 'ok' ? result.data : null
    },
    enabled: open,
    ...LOOKUP,
  }).data
  const outputs = useQuery({
    queryKey: ['runReceipt', runId, 'files'],
    queryFn: async () => {
      const result = await client.listRunFiles(runId, agentId)
      return result.status === 'ok' ? result.data.files : []
    },
    enabled: open,
    ...LOOKUP,
  }).data
  const receipt = detail
    ? buildReceipt(
        detail,
        (outputs ?? []).map(file => file.name)
      )
    : null

  return (
    <Collapsible
      open={open}
      onOpenChange={setOpen}
      data-testid="run-receipt"
      className="ms-12 rounded-lg border bg-muted/30 px-3 py-2 text-xs"
    >
      <div className="flex items-center gap-2">
        <CollapsibleTrigger className="group flex items-center gap-1 text-muted-foreground hover:text-foreground">
          <ChevronRight
            aria-hidden
            className="size-3.5 transition-transform group-data-[state=open]:rotate-90 rtl:rotate-180"
          />
          <span
            className={cn(
              'font-medium',
              failed ? 'text-destructive' : 'text-foreground'
            )}
          >
            {failed ? t('chat.receipt.failed') : t('chat.receipt.title')}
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
        {receipt && (
          <p className="text-muted-foreground">
            {t(`chat.receipt.${receipt.status}`)}
          </p>
        )}
        {receipt && receipt.files.length > 0 && (
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-muted-foreground">
              {t('chat.receipt.files')}
            </span>
            {receipt.files.map(name => (
              <RunFileChip key={name} runId={runId} name={name} />
            ))}
          </div>
        )}
        {receipt && receipt.approvals > 0 && (
          <p className="text-muted-foreground">
            {t('chat.receipt.approvals', { count: receipt.approvals })}
          </p>
        )}
      </CollapsibleContent>
    </Collapsible>
  )
}

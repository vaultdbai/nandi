import { useTranslation } from 'react-i18next'
import { ShieldBan } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from '@/components/ui/collapsible'
import { useAllowBlockedTracker } from '@/hooks/useTrackers'
import type { RunEventRecord } from '@/lib/bindings'
import { blockedTrackers } from './blocked-trackers-model'
import { ReportTrackerLink } from './ReportTrackerLink'

/** Commands reject with the core's error string, not an `Error` */
function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

/**
 * A run's "N trackers blocked" line: the hosts the browser refused as
 * trackers without asking, each with Allow once (while the run goes) and
 * Always. Nothing when none were blocked.
 */
export function BlockedTrackers({
  agentId,
  runId,
  active,
  events,
}: {
  agentId: string
  runId: string
  /** Allow once lasts for the run, so only while it goes */
  active: boolean
  events: RunEventRecord[]
}) {
  const { t } = useTranslation()
  const allow = useAllowBlockedTracker()
  const trackers = blockedTrackers(events)
  if (trackers.length === 0) return null

  const choose = (host: string, always: boolean) =>
    allow.mutate(
      { agentId, runId, host, always },
      {
        onError: error =>
          toast.error(t('trackers.allowFailed'), {
            description: errorText(error),
          }),
      }
    )

  return (
    <Collapsible className="rounded-lg border">
      <CollapsibleTrigger className="flex w-full items-center gap-2 px-3 py-2 text-start text-sm font-medium">
        <ShieldBan className="size-4 text-muted-foreground" aria-hidden />
        {t('trackers.blocked', { count: trackers.length })}
      </CollapsibleTrigger>
      <CollapsibleContent className="flex flex-col gap-2 px-3 pb-3">
        <p className="text-xs text-muted-foreground">{t('trackers.hint')}</p>
        <ul className="flex flex-col divide-y rounded-md border">
          {trackers.map(tracker => (
            <li
              key={tracker.host}
              className="flex flex-wrap items-center gap-2 px-3 py-2 text-sm"
            >
              <code dir="ltr" className="min-w-0 flex-1 truncate font-mono">
                {tracker.host}
              </code>
              <ReportTrackerLink report="notTracker" host={tracker.host} />
              {tracker.allowed ? (
                <span className="text-xs text-muted-foreground">
                  {t(`trackers.allowed.${tracker.allowed}`)}
                </span>
              ) : (
                <>
                  {active && (
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={allow.isPending}
                      aria-label={t('trackers.allowOnceLabel', {
                        host: tracker.host,
                      })}
                      onClick={() => choose(tracker.host, false)}
                    >
                      {t('trackers.allowOnce')}
                    </Button>
                  )}
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={allow.isPending}
                    aria-label={t('trackers.alwaysLabel', {
                      host: tracker.host,
                    })}
                    onClick={() => choose(tracker.host, true)}
                  >
                    {t('trackers.always')}
                  </Button>
                </>
              )}
            </li>
          ))}
        </ul>
      </CollapsibleContent>
    </Collapsible>
  )
}

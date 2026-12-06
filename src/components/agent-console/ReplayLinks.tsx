/**
 * The links between a run and its replays, under Run detail's title:
 * "Replayed from run X, step N" (and whether the agent had changed since),
 * and "Replays: run Y (step N), …".
 */
import { useTranslation } from 'react-i18next'
import { CornerLeftUp, RotateCcw } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { useReplayLinks } from '@/hooks/useRunReplay'
import { useNavigationStore } from '@/store/navigation-store'
import { shortRunId } from './run-replay-model'

function openRun(runId: string) {
  useNavigationStore.getState().navigate({ kind: 'run-detail', runId })
}

export function ReplayLinks({ runId }: { runId: string }) {
  const { t } = useTranslation()
  const { data: links } = useReplayLinks(runId)
  if (!links) return null
  const from = links.replayedFrom
  return (
    <>
      {from && (
        <div className="flex flex-wrap items-center gap-x-1 ps-9 text-xs text-muted-foreground">
          <CornerLeftUp className="size-3.5 shrink-0" aria-hidden />
          <Button
            variant="link"
            size="sm"
            className="h-auto p-0 text-xs"
            title={from.runId}
            onClick={() => openRun(from.runId)}
          >
            {t('runDetail.replay.replayedFrom', {
              id: shortRunId(from.runId),
              step: from.fromStep + 1,
            })}
          </Button>
          {from.model && (
            <span>
              {t('runDetail.replay.onModel')}{' '}
              <code dir="ltr" className="font-mono">
                {from.model}
              </code>
            </span>
          )}
          {from.newDefinition && (
            <span className="text-warning">
              {t('runDetail.replay.newDefinition')}
            </span>
          )}
        </div>
      )}
      {links.replays.length > 0 && (
        <div className="flex flex-wrap items-center gap-x-2 ps-9 text-xs text-muted-foreground">
          <RotateCcw className="size-3.5 shrink-0" aria-hidden />
          <span>{t('runDetail.replay.replays')}</span>
          {links.replays.map(replay => (
            <Button
              key={replay.runId}
              variant="link"
              size="sm"
              className="h-auto p-0 text-xs"
              title={replay.runId}
              onClick={() => openRun(replay.runId)}
            >
              {t('runDetail.replay.replayLink', {
                id: shortRunId(replay.runId),
                step: replay.fromStep + 1,
              })}
            </Button>
          ))}
        </div>
      )}
    </>
  )
}

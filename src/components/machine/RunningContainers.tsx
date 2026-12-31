import { useTranslation } from 'react-i18next'
import { useNow } from '@/components/agents/task-utils'
import { Square } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Field, FieldDescription, FieldLabel } from '@/components/ui/field'
import { Spinner } from '@/components/ui/spinner'
import {
  useContainers,
  useStopContainer,
  useStopIdleContainers,
} from '@/hooks/useMachine'
import { formatDuration } from '@/lib/format-time'
import {
  describeContainer,
  canStop,
  hasStoppableIdle,
  runningForMs,
} from './containers-model'

/**
 * Settings › This computer › Running containers: what Nandi has started,
 * how long it has run, and Stop. Read and stop only.
 */
export function RunningContainers() {
  const { t } = useTranslation()
  const containers = useContainers()
  const stop = useStopContainer()
  const stopIdle = useStopIdleContainers()
  const now = useNow(true, 30_000)
  const rows = containers.data ?? []
  return (
    <Field>
      <div className="flex items-start gap-3">
        <div className="flex-1 space-y-0.5">
          <FieldLabel>{t('machine.containers.label')}</FieldLabel>
          <FieldDescription>{t('machine.containers.hint')}</FieldDescription>
        </div>
        <Button
          size="sm"
          variant="outline"
          disabled={stopIdle.isPending || !hasStoppableIdle(rows)}
          onClick={() => stopIdle.mutate()}
        >
          {stopIdle.isPending ? <Spinner /> : null}
          {t('machine.containers.stopIdle')}
        </Button>
      </div>
      {containers.error ? (
        <p className="text-sm text-muted-foreground">
          {t('machine.containers.unavailable')}
        </p>
      ) : rows.length === 0 ? (
        <p className="text-sm text-muted-foreground">
          {t('machine.containers.none')}
        </p>
      ) : (
        <ul className="divide-y rounded-md border">
          {rows.map(row => {
            const label = describeContainer(row)
            return (
              <li key={row.id} className="flex items-center gap-3 px-3 py-2">
                <div className="min-w-0 flex-1">
                  <p className="truncate text-sm">
                    {t(label.key, label.params)}
                  </p>
                  <p className="text-xs text-muted-foreground">
                    {t('machine.containers.runningFor', {
                      time: formatDuration(runningForMs(row, now)),
                    })}
                    {row.idleForSecs !== null &&
                      ` · ${t('machine.containers.idleFor', {
                        time: formatDuration(row.idleForSecs * 1000),
                      })}`}
                  </p>
                </div>
                {canStop(row) ? (
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={stop.isPending}
                    onClick={() => stop.mutate(row.id)}
                  >
                    <Square />
                    {t('machine.containers.stop')}
                  </Button>
                ) : null}
              </li>
            )
          })}
        </ul>
      )}
    </Field>
  )
}

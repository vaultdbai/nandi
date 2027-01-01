import { useTranslation } from 'react-i18next'
import { AlertCircle, Check, CircleDashed, Minus } from 'lucide-react'
import { HelpGuideDialog } from '@/components/help/HelpGuideDialog'
import {
  isChecking,
  READY_TOPICS,
  type ReadyItem,
} from '@/components/onboarding/ready-model'
import { Button } from '@/components/ui/button'
import { Spinner } from '@/components/ui/spinner'
import {
  DOCKER_NOT_READY,
  STATUS_UNREADABLE,
  useReadyStore,
} from '@/store/ready-store'
import { useUIStore } from '@/store/ui-store'

export interface StepReadyProps {
  onFinish: () => void
  onBack: () => void
  finishing: boolean
  /**
   * Show the guide's window here: setup runs before the main window, which
   * is where it normally lives
   */
  withHelp: boolean
}

/**
 * Onboarding, last step: "Getting Nandi ready". The downloads started when
 * the registries step was left, so most are done or running by now. Nothing
 * blocks: Finish is always on, and what isn't done keeps going or runs when
 * first needed.
 */
export function StepReady({
  onFinish,
  onBack,
  finishing,
  withHelp,
}: StepReadyProps) {
  const { t } = useTranslation()
  const items = useReadyStore(state => state.items)
  const retry = useReadyStore(state => state.retry)
  const busy = items.some(
    item => item.state === 'running' || item.state === 'pending'
  )
  return (
    <div className="flex flex-col gap-6">
      <div className="space-y-1">
        <h2 className="text-lg font-semibold">{t('onboarding.ready.title')}</h2>
        <p className="text-sm text-muted-foreground">
          {t('onboarding.ready.description')}
        </p>
      </div>
      <ul className="flex flex-col gap-3">
        {items.map(item => (
          <ReadyRow key={item.id} item={item} onRetry={() => retry(item.id)} />
        ))}
      </ul>
      <p className="text-xs text-muted-foreground">
        {busy
          ? t('onboarding.ready.keepsGoing')
          : t('onboarding.ready.laterNote')}
      </p>
      <div className="flex items-center justify-between gap-2">
        <Button variant="ghost" disabled={finishing} onClick={onBack}>
          {t('onboarding.back')}
        </Button>
        <Button disabled={finishing} onClick={onFinish}>
          {finishing ? <Spinner /> : null}
          {t('onboarding.ready.finish')}
        </Button>
      </div>
      {withHelp && <HelpGuideDialog />}
    </div>
  )
}

function ReadyRow({ item, onRetry }: { item: ReadyItem; onRetry: () => void }) {
  const { t } = useTranslation()
  const failed = item.state === 'failed'
  const words =
    item.error === DOCKER_NOT_READY
      ? t('onboarding.ready.dockerMissing')
      : item.error === STATUS_UNREADABLE
        ? t('onboarding.ready.statusUnreadable')
        : item.error
  return (
    <li className="flex flex-col gap-1 rounded-md border p-3">
      <div className="flex items-center gap-2 text-sm">
        <StateIcon state={item.state} />
        <span className="font-medium">
          {t(`onboarding.ready.item.${item.id}`)}
        </span>
        <span className="text-xs text-muted-foreground">
          {t(`onboarding.ready.state.${item.state}`)}
        </span>
      </div>
      {isChecking(item) && (
        <p className="text-xs text-muted-foreground ps-6">
          {t('onboarding.ready.checking')}
        </p>
      )}
      {item.state === 'skipped' && (
        <p className="text-xs text-muted-foreground ps-6">
          {t(`onboarding.ready.skipped.${item.id}`)}
        </p>
      )}
      {failed && (
        <div className="flex flex-col gap-2 ps-6">
          {words && <p className="text-xs text-destructive">{words}</p>}
          <div className="flex flex-wrap items-center gap-2">
            <Button variant="outline" size="sm" onClick={onRetry}>
              {t('onboarding.ready.retry')}
            </Button>
            {READY_TOPICS[item.id].map(topic => (
              <Button
                key={topic}
                variant="link"
                size="sm"
                className="h-auto p-0 text-xs"
                onClick={() => useUIStore.getState().openHelp(topic)}
              >
                {t(`onboarding.ready.ask.${topic}`)}
              </Button>
            ))}
          </div>
        </div>
      )}
    </li>
  )
}

function StateIcon({ state }: { state: ReadyItem['state'] }) {
  switch (state) {
    case 'running':
      return <Spinner className="size-4" />
    case 'done':
      return <Check className="size-4 text-primary" />
    case 'failed':
      return <AlertCircle className="size-4 text-destructive" />
    case 'skipped':
      return <Minus className="size-4 text-muted-foreground" />
    case 'pending':
      return <CircleDashed className="size-4 text-muted-foreground" />
  }
}

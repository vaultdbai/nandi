/**
 * Settings › Pilots: which pilots this agent may use. Every pilot of this
 * computer has a switch: on lists it in the agent's agent.md and grants it
 * (`set_agent_pilot`, through the gold copy), off takes it out. A pilot
 * that isn't installed shows Install (the Library's install), and may be
 * switched on anyway: the agent then offers its setup card. What each
 * action asks stays in Permissions. A pack's agent lists its own pilots.
 */
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
import { useQueryClient } from '@tanstack/react-query'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { Switch } from '@/components/ui/switch'
import { PilotInstallLog } from './PilotInstallLog'
import {
  pilotQueryKeys,
  useAgentPilotChoices,
  usePilotAction,
  useSetAgentPilot,
} from '@/hooks/usePilots'

export function AgentPilots({
  agentId,
  readOnly,
}: {
  agentId: string
  /** A pack's agent: shown, not changed */
  readOnly: boolean
}) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const choices = useAgentPilotChoices(agentId)
  const setPilot = useSetAgentPilot(agentId)
  const action = usePilotAction()

  if (choices.isPending) return <Skeleton className="h-16" />
  if (choices.isError) {
    return (
      <p className="text-xs text-muted-foreground">
        {t('agentPage.pilots.loadError')}
      </p>
    )
  }

  const toggle = (pilotId: string, listed: boolean) =>
    setPilot.mutate(
      { pilotId, listed },
      { onError: error => toast.error(error.message) }
    )

  const install = (pilotId: string) =>
    action.mutate(
      { pilotId, action: 'install' },
      {
        onSettled: () =>
          queryClient.invalidateQueries({
            queryKey: pilotQueryKeys.choices(agentId),
          }),
      }
    )

  return (
    <div className="flex flex-col gap-2">
      <p className="text-xs text-muted-foreground">
        {t('agentPage.pilots.hint')}
      </p>
      {readOnly && (
        <Alert>
          <AlertDescription>{t('agentPage.pilots.readOnly')}</AlertDescription>
        </Alert>
      )}
      {choices.data.length === 0 && (
        <p className="text-xs text-muted-foreground">
          {t('agentPage.pilots.none')}
        </p>
      )}
      <ul className="divide-y rounded-md border">
        {choices.data.map(choice => (
          <li
            key={choice.pilotId}
            className="flex flex-wrap items-start justify-between gap-3 p-3"
          >
            <div className="min-w-0 flex-1">
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-sm font-medium">{choice.name}</span>
                {!choice.installed && (
                  <Badge variant="outline">
                    {t('agentPage.pilots.notInstalled')}
                  </Badge>
                )}
              </div>
              <p className="text-xs text-muted-foreground">
                {choice.description}
              </p>
            </div>
            <div className="flex shrink-0 items-center gap-2">
              {!choice.installed && (
                <Button
                  size="sm"
                  variant="outline"
                  disabled={action.isPending}
                  onClick={() => install(choice.pilotId)}
                >
                  {t('agentPage.pilots.install')}
                </Button>
              )}
              <Switch
                checked={choice.listed}
                disabled={readOnly || setPilot.isPending}
                aria-label={t('agentPage.pilots.toggle', {
                  pilot: choice.name,
                })}
                onCheckedChange={listed => toggle(choice.pilotId, listed)}
              />
            </div>
            {(action.isPending || action.isError) &&
              action.variables?.pilotId === choice.pilotId &&
              action.variables.action === 'install' && (
                <div className="basis-full">
                  <PilotInstallLog
                    key={action.submittedAt}
                    pilotId={choice.pilotId}
                  />
                </div>
              )}
          </li>
        ))}
      </ul>
    </div>
  )
}

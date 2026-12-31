import { useCallback, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { client } from '@/lib/client'
import { useSetAgentPilot } from '@/hooks/usePilots'

const BROWSER_PILOT = 'browser'

/**
 * Opens an agent's own page or open port in THAT agent's visible browser
 * (its allowed sites and cards apply), never the system browser. When the
 * agent can't use that browser, `notice` says why in plain words with a
 * button to list and allow it.
 */
export function useOpenAgentPage(agentId: string) {
  const { t } = useTranslation()
  const [problem, setProblem] = useState<{ url: string; reason: string } | null>(
    null
  )
  const setPilot = useSetAgentPilot(agentId)

  const open = useCallback(
    async (url: string) => {
      const result = await client.openAgentPage(agentId, url)
      setProblem(
        result.status === 'error' ? { url, reason: String(result.error) } : null
      )
    },
    [agentId]
  )

  const allow = async () => {
    if (!problem) return
    await setPilot.mutateAsync({ pilotId: BROWSER_PILOT, listed: true })
    await open(problem.url)
  }

  const notice: ReactNode = problem ? (
    <div role="alert" className="space-y-1 text-xs text-destructive">
      <p>{problem.reason}</p>
      <Button
        type="button"
        size="sm"
        variant="outline"
        disabled={setPilot.isPending}
        onClick={() => void allow()}
      >
        {t('agentPage.openPage.allowBrowser')}
      </Button>
    </div>
  ) : null

  return { open, notice }
}

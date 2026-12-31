import { useTranslation } from 'react-i18next'
import { useQuery } from '@tanstack/react-query'
import { Button } from '@/components/ui/button'
import { client } from '@/lib/client'
import { useOpenAgentPage } from './useOpenAgentPage'

/**
 * "Pages": opens the web pages the agent wrote to show its results
 * (`pages/index.html` in its work folder) in its own browser, when it has
 * written one.
 */
export function AgentPagesLink({ agentId }: { agentId: string }) {
  const { t } = useTranslation()
  const { open, notice } = useOpenAgentPage(agentId)
  const { data: url } = useQuery({
    queryKey: ['agents', agentId, 'pages'],
    refetchInterval: 15_000,
    queryFn: async () => {
      const result = await client.getAgentPagesUrl(agentId)
      if (result.status === 'error') throw new Error(result.error)
      return result.data
    },
  })
  return (
    <div className="space-y-1">
      <p className="text-sm font-medium">{t('agentPage.pages.label')}</p>
      {url ? (
        <Button
          type="button"
          size="sm"
          variant="outline"
          onClick={() => void open(url)}
        >
          {t('agentPage.pages.open')}
        </Button>
      ) : (
        <p className="text-xs text-muted-foreground">
          {t('agentPage.pages.none')}
        </p>
      )}
      {notice}
    </div>
  )
}

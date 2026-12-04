import { useTranslation } from 'react-i18next'
import { useQuery } from '@tanstack/react-query'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { openUrl } from '@tauri-apps/plugin-opener'
import { client, isDesktop } from '@/lib/client'
import { logger } from '@/lib/logger'
import { parsePorts } from './agent-ports-model'

/**
 * "Which ports should Nandi open?": container ports typed as "3000, 8080",
 * each opened on 127.0.0.1 only. With `agentId`, the open ports of its
 * running container: "container 3000 → http://127.0.0.1:53124".
 */
export function AgentPortsField({
  idPrefix,
  value,
  onChange,
  agentId,
  disabled = false,
}: {
  idPrefix: string
  value: string
  onChange: (value: string) => void
  agentId?: string
  disabled?: boolean
}) {
  const { t } = useTranslation()
  const { error } = parsePorts(value)
  const open = useQuery({
    queryKey: ['agents', agentId, 'ports'],
    enabled: Boolean(agentId),
    refetchInterval: 10_000,
    queryFn: async () => {
      const result = await client.getAgentPorts(agentId ?? '')
      if (result.status === 'error') throw new Error(result.error)
      return result.data
    },
  })
  const id = `${idPrefix}-ports`
  return (
    <div className="space-y-1.5">
      <Label htmlFor={id}>{t('agentPage.ports.label')}</Label>
      <Input
        id={id}
        dir="ltr"
        inputMode="numeric"
        disabled={disabled}
        value={value}
        placeholder="3000"
        onChange={event => onChange(event.target.value)}
      />
      {error ? (
        <p role="alert" className="text-xs text-destructive">
          {t(error)}
        </p>
      ) : (
        <p className="text-xs text-muted-foreground">
          {t('agentPage.ports.hint')}
        </p>
      )}
      {(open.data ?? []).map(mapping => (
        <p key={mapping.containerPort} className="text-xs" dir="ltr">
          {t('agentPage.ports.mapping', {
            port: mapping.containerPort,
            url: mapping.url,
          })}{' '}
          <a
            className="font-medium text-primary underline underline-offset-4"
            href={mapping.url}
            onClick={event => {
              event.preventDefault()
              if (!isDesktop()) {
                window.open(mapping.url, '_blank', 'noopener,noreferrer')
                return
              }
              openUrl(mapping.url).catch((error: unknown) => {
                logger.warn('Failed to open a port', { error })
              })
            }}
          >
            {t('agentPage.ports.open')}
          </a>
        </p>
      ))}
    </div>
  )
}

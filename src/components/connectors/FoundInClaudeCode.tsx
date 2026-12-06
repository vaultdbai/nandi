import { useTranslation } from 'react-i18next'
import { Download, Plug } from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { FoundServerInfo } from '@/lib/bindings'
import { originLabel } from './found-servers-model'

/**
 * Found in Claude Code: a server in Claude Code's or Claude Desktop's
 * settings, or in `.mcp.json` in a shared folder. A card, never an
 * install: it runs and gets grants only after Review (the Add MCP server
 * dialog, pre-filled with names only).
 */
export function FoundCard({
  server,
  onReview,
}: {
  server: FoundServerInfo
  onReview: () => void
}) {
  const { t } = useTranslation()
  const runs =
    server.transport.type === 'http'
      ? server.transport.url
      : [server.transport.command, ...server.transport.args].join(' ')
  const secrets = [...server.envNames, ...server.headerNames]
  return (
    <article
      data-testid={`found-server-${server.key}`}
      className="flex flex-col gap-2 rounded-xl border border-dashed bg-card p-4 text-card-foreground"
    >
      <div className="flex items-start gap-2">
        <Plug aria-hidden className="mt-0.5 size-4 text-muted-foreground" />
        <div className="min-w-0 flex-1">
          <h3 className="truncate text-sm font-medium">{server.name}</h3>
          <p className="truncate text-xs text-muted-foreground">
            {t(originLabel(server.origin), {
              folder: 'folder' in server.origin ? server.origin.folder : '',
            })}
          </p>
        </div>
        {server.status.kind === 'needsThisComputer' ? (
          <Badge variant="outline">{t('foundServers.needsThisComputer')}</Badge>
        ) : (
          <Badge variant="secondary">{t('foundServers.needsReview')}</Badge>
        )}
      </div>
      <p className="truncate font-mono text-xs text-muted-foreground" dir="ltr">
        {runs}
      </p>
      {secrets.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t('foundServers.secrets', { names: secrets.join(', ') })}
        </p>
      )}
      {server.status.kind === 'needsThisComputer' ? (
        <p className="text-xs text-muted-foreground">{server.status.reason}</p>
      ) : (
        <div className="mt-auto flex justify-end">
          <Button size="sm" onClick={onReview}>
            {t('foundServers.review')}
          </Button>
        </div>
      )}
    </article>
  )
}

/** Shows (and looks again for) the servers in Claude Code's settings */
export function FindInClaudeCodeButton({ onClick }: { onClick: () => void }) {
  const { t } = useTranslation()
  return (
    <Button size="sm" variant="outline" onClick={onClick}>
      <Download />
      {t('foundServers.button')}
    </Button>
  )
}

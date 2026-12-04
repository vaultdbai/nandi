import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { AgentAvatar } from '@/components/agent-console/AgentAvatar'
import { AgentStatusPill } from '@/components/agent-console/AgentStatusIndicator'
import { effectiveStatus } from '@/components/agent-console/agent-status'
import { AgentMenu } from '@/components/sharing/AgentMenu'
import { AgentSharingDialog } from '@/components/sharing/AgentSharingDialog'
import { sharingOf } from '@/hooks/useAgentSharing'
import { useSharedByMe } from '@/hooks/useSharedAgents'
import { formatRelativeTime } from '@/lib/format-time'
import type { AgentOverview } from '@/lib/bindings'
import { useCurrentTurn } from '@/store/agent-store'
import { useNavigationStore } from '@/store/navigation-store'
import type { AgentInfo } from '@/types/agent'
import { AgentHealthCells } from './AgentHealthCells'
import { DeleteAgentDialog } from './DeleteAgentDialog'
import {
  runtimeDetail,
  runtimeName,
  sharedLabel,
  type AgentProblem,
} from './agent-page-model'
import { ProblemLine } from './ProblemLine'

/**
 * One agent as a tile, like the Library's: avatar, name and status,
 * description, where it runs, its week and its problem. The whole tile
 * opens the agent; its menu is always visible.
 */
export function AgentCard({
  agent,
  overview,
  problem,
  defaultModel,
}: {
  agent: AgentInfo
  overview: AgentOverview | undefined
  problem: AgentProblem | null
  defaultModel: string | null
}) {
  const { t, i18n } = useTranslation()
  const turn = useCurrentTurn(agent.id)
  const byMe = useSharedByMe()
  const [menuOpen, setMenuOpen] = useState(false)
  const [sharingOpen, setSharingOpen] = useState(false)
  const [deleting, setDeleting] = useState(false)

  const detail = overview ? runtimeDetail(overview, defaultModel) : null
  const shared = sharedLabel(agent)
  const sharedText =
    shared.kind === 'from'
      ? t('agentPage.list.from', { publisher: shared.publisher })
      : sharingOf(byMe.data, agent.id).relay
        ? t('agentPage.list.relay')
        : null
  const open = () =>
    useNavigationStore.getState().navigate({ kind: 'agent', agentId: agent.id })

  return (
    <article
      data-testid={`agent-card-${agent.id}`}
      onClick={open}
      onContextMenu={event => {
        event.preventDefault()
        setMenuOpen(true)
      }}
      className="flex cursor-pointer flex-col gap-2 rounded-xl border bg-card p-4 text-card-foreground shadow-xs transition-colors hover:bg-accent/30"
    >
      <div className="flex items-start gap-3">
        <AgentAvatar agent={agent} className="size-9 shrink-0" />
        <div className="min-w-0 flex-1">
          <h3 className="flex items-center gap-2 text-sm font-medium">
            <button
              type="button"
              className="truncate text-start hover:underline focus-visible:underline"
              onClick={event => {
                event.stopPropagation()
                open()
              }}
            >
              {agent.name}
            </button>
            <AgentStatusPill status={effectiveStatus(agent, turn)} />
          </h3>
          <p className="line-clamp-2 text-xs text-muted-foreground">
            {agent.status === 'error'
              ? t('agentPage.list.cantLoad')
              : agent.description || t('agentPage.list.noDescription')}
          </p>
        </div>
        <div onClick={event => event.stopPropagation()}>
          <AgentMenu
            agent={agent}
            open={menuOpen}
            onOpenChange={setMenuOpen}
            onOpenSharing={() => setSharingOpen(true)}
            onDelete={() => setDeleting(true)}
          />
        </div>
      </div>

      <p className="truncate text-xs text-muted-foreground">
        {[
          runtimeName(overview?.runtime ?? 'native'),
          detail?.kind === 'container'
            ? t('agentPage.where.container')
            : detail?.label || t('agentPage.model.default'),
          ...(sharedText ? [sharedText] : []),
        ].join(' · ')}
      </p>

      <div className="flex items-center gap-2">
        {overview && <AgentHealthCells days={overview.days} />}
        <span className="truncate text-xs text-muted-foreground">
          {!overview || overview.runs === 0
            ? t('agentPage.list.noRuns')
            : overview.failed > 0
              ? t('agentPage.list.runsFailed', {
                  count: overview.runs,
                  failed: overview.failed,
                })
              : t('agentPage.list.runs', { count: overview.runs })}
        </span>
      </div>
      {problem ? (
        <ProblemLine problem={problem} />
      ) : (
        overview?.lastRunAt != null && (
          <span className="truncate text-xs text-muted-foreground">
            {t('agentPage.list.lastRun', {
              when: formatRelativeTime(overview.lastRunAt, i18n.language),
            })}
          </span>
        )
      )}

      <AgentSharingDialog
        agent={agent}
        open={sharingOpen}
        onOpenChange={setSharingOpen}
      />
      <DeleteAgentDialog
        agent={agent}
        open={deleting}
        onOpenChange={setDeleting}
      />
    </article>
  )
}

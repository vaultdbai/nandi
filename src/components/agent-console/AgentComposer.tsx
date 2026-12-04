import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ShieldAlert } from 'lucide-react'
import { AskBox } from '@/components/ask/AskBox'
import { LlmKeyNotice } from '@/components/layout/LlmKeyNotice'
import { ConsentDialog } from '@/components/marketplace/ConsentDialog'
import { Button } from '@/components/ui/button'
import { useAgentConsent } from '@/hooks/useMarketplace'
import { sendAgentMessage } from '@/lib/agent-actions'
import { askContextForView, openEditInStudio } from '@/lib/ask'
import { useAgent, useCurrentRun } from '@/store/agent-store'
import { useNavigationStore } from '@/store/navigation-store'

/**
 * The agent page's message box: Chat messages the agent (queued while a
 * run is going), Ask asks about it. It used to be the bottom bar docked on
 * every page; v1 keeps it only where you talk to an agent. A pack agent
 * you haven't allowed yet can't take a message: the box says so and
 * offers the review instead of sending into a refusal.
 */
export function AgentComposer({ agentId }: { agentId: string }) {
  const { t } = useTranslation()
  const agent = useAgent(agentId)?.agent
  const run = useCurrentRun(agentId)
  const view = useNavigationStore(state => state.current)
  const shared = agent != null && agent.origin.kind !== 'local'
  const consent = useAgentConsent(agentId, shared)
  const needsConsent = shared && consent.data?.satisfied === false
  const [reviewing, setReviewing] = useState(false)

  return (
    <div className="shrink-0">
      <LlmKeyNotice />
      <div className="border-t bg-background px-4 pt-3 pb-3">
        {needsConsent && (
          <div
            role="status"
            className="mx-auto mb-2 flex max-w-3xl items-center gap-2 text-sm"
          >
            <ShieldAlert className="size-4 shrink-0 text-warning" />
            <p className="min-w-0 flex-1 text-muted-foreground">
              {t('composer.needsConsent', {
                agentName: agent?.name ?? agentId,
              })}
            </p>
            <Button size="sm" onClick={() => setReviewing(true)}>
              {t('marketplace.banner.review')}
            </Button>
          </div>
        )}
        <AskBox
          className="mx-auto max-w-3xl"
          context={askContextForView(view)}
          placeholder={t('ask.placeholder.agent', {
            agentName: agent?.name ?? agentId,
          })}
          onApplyEdit={openEditInStudio}
          chat={{
            placeholder: t(
              // Mid-run, a message waits in the agent's queue
              run
                ? 'composer.placeholder.agentBusy'
                : 'composer.placeholder.agent',
              { agentName: agent?.name ?? agentId }
            ),
            disabled: !agent || needsConsent,
            onSend: (text, attachments) =>
              sendAgentMessage(agentId, text, attachments),
          }}
        />
      </div>
      <ConsentDialog
        status={reviewing && consent.data ? consent.data : null}
        onOpenChange={setReviewing}
      />
    </div>
  )
}

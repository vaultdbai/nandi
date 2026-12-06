import { useTranslation } from 'react-i18next'
import { ChevronRight, MessageSquare } from 'lucide-react'
import { Button } from '@/components/ui/button'
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from '@/components/ui/collapsible'
import { labelText } from '@/components/live-runs/live-run-model'
import { displayAgent } from '@/lib/agent-identity'
import { ApprovalRequestCard } from '@/components/agent-console/ApprovalRequestCard'
import { decideApproval } from '@/lib/agent-actions'
import type { AgentInfo, ChatSummary, PendingApproval } from '@/lib/bindings'
import { useNavigationStore } from '@/store/navigation-store'
import { AgentMark } from './AgentMark'
import { ChatStatePill } from './ChatStatePill'
import { StopChildButton } from './ChildControls'
import { childIsLive } from './child-control-model'
import { chatLabel, childChats } from './nandi-home-model'

const open = (chat: ChatSummary) =>
  useNavigationStore
    .getState()
    .navigate({ kind: 'nandi', conversationId: chat.id })

/**
 * One child chat, compact: its agent, its title, its live state and a way
 * to open it. In a parent's chat it stands for the `delegate_to_agent`
 * call that started it, with the child's waiting approvals under it (the
 * same records as in the child chat, answered from either); in a chat list
 * it sits under its parent.
 */
export function ChildChatCard({
  chat,
  agents,
  approvals = [],
}: {
  chat: ChatSummary
  agents: readonly AgentInfo[]
  /** The child's pending approvals, shown under the card */
  approvals?: readonly PendingApproval[]
}) {
  const { t } = useTranslation()
  const agent =
    agents.find(a => a.id === chat.agentId) ??
    displayAgent(chat.agentId, chat.agentId)
  const title = labelText(chatLabel(chat, agents), t)
  const card = (
    <div
      data-child-chat={chat.id}
      aria-label={t('liveWork.childChat', { name: agent.name, title })}
      className="flex items-center gap-2 rounded-lg border bg-card px-3 py-2"
    >
      <AgentMark agent={agent} className="size-6 shrink-0" />
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="truncate text-sm font-medium">{title}</span>
        <span className="truncate text-xs text-muted-foreground">
          {agent.name}
        </span>
      </span>
      <ChatStatePill state={chat.state} />
      {childIsLive(chat.state) && <StopChildButton conversationId={chat.id} />}
      <Button size="sm" variant="ghost" onClick={() => open(chat)}>
        <MessageSquare />
        {t('liveWork.openChat')}
      </Button>
    </div>
  )
  if (approvals.length === 0) return card
  return (
    <div className="flex flex-col gap-2">
      {card}
      {approvals.map(approval => (
        <ApprovalRequestCard
          key={approval.id}
          message={{
            id: approval.id,
            tool: approval.tool,
            args: approval.args,
            status: 'pending',
            createdAt: approval.createdAt,
            expiresAt: approval.expiresAt,
          }}
          agentName={agent.name}
          onDecide={(approvalId, decision) =>
            decideApproval(approval.agentId, approvalId, decision)
          }
        />
      ))}
    </div>
  )
}

/**
 * `parentId`'s child chats, folded until asked (their own children fold
 * under each of them). Nothing when it has none.
 */
export function ChildChats({
  parentId,
  chats,
  agents,
}: {
  parentId: string
  chats: readonly ChatSummary[]
  agents: readonly AgentInfo[]
}) {
  const { t } = useTranslation()
  const children = childChats(chats, parentId)
  if (children.length === 0) return null
  return (
    <Collapsible className="ms-6 mt-1">
      <CollapsibleTrigger className="group flex items-center gap-1 px-1 text-xs text-muted-foreground hover:text-foreground">
        <ChevronRight
          aria-hidden
          className="size-3.5 transition-transform group-data-[state=open]:rotate-90 rtl:rotate-180"
        />
        {t('nandiHome.children', { count: children.length })}
      </CollapsibleTrigger>
      <CollapsibleContent>
        <ul className="mt-1 flex flex-col gap-1">
          {children.map(child => (
            <li key={child.id}>
              <ChildChatCard chat={child} agents={agents} />
              <ChildChats parentId={child.id} chats={chats} agents={agents} />
            </li>
          ))}
        </ul>
      </CollapsibleContent>
    </Collapsible>
  )
}

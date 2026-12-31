import { useEffect } from 'react'
import { useTranslation } from 'react-i18next'
import { ArrowLeft, ChevronRight, Pin, PinOff, Settings2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from '@/components/ui/collapsible'
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
} from '@/components/ui/empty'
import { ScrollArea } from '@/components/ui/scroll-area'
import { Spinner } from '@/components/ui/spinner'
import { MessageList } from '@/components/agent-console/MessageList'
import { isWorking } from '@/components/agent-console/working'
import { AskBox } from '@/components/ask/AskBox'
import { mentionTarget, mentionables } from '@/components/ask/mention-model'
import { useGroups } from '@/hooks/useGroups'
import { useNetworkSnapshot } from '@/hooks/useNetwork'
import { useOwnInstanceId } from '@/hooks/useRelay'
import { labelText } from '@/components/live-runs/live-run-model'
import { LiveRunsSection } from '@/components/live-runs/LiveRunsSection'
import { LiveBadge, LiveStop } from '@/components/live-runs/LiveRunView'
import { BrowserQuestion } from '@/components/live-runs/BrowserQuestion'
import { ViewHeader } from '@/components/views/ViewHeader'
import { useAgents } from '@/hooks/useAgents'
import { useChats } from '@/hooks/useChats'
import { useLiveRuns } from '@/hooks/useRuns'
import {
  askPeople,
  decideApproval,
  sendChatMessage,
  startChat,
} from '@/lib/agent-actions'
import { defaultAgentName, displayAgent } from '@/lib/agent-identity'
import { loadConversation } from '@/lib/agent-sync'
import { askContextForView, openEditInStudio } from '@/lib/ask'
import {
  DEFAULT_AGENT,
  type AgentInfo,
  type AttachmentInfo,
  type ChatSummary,
} from '@/lib/bindings'
import { formatRelativeTime } from '@/lib/format-time'
import { useConversation } from '@/store/agent-store'
import { useChatPinsStore } from '@/store/chat-pins-store'
import { useNavigationStore } from '@/store/navigation-store'
import { AgentMark, NandiMark } from './AgentMark'
import { ChatStatePill } from './ChatStatePill'
import { ChildChats } from './ChildChats'
import { ChildMessageBox, StopChildrenButton } from './ChildControls'
import { Examples } from './Examples'
import {
  chatAgentId,
  chatLabel,
  conversationView,
  groupChatsByState,
  isAutomationChat,
  isChildChat,
  isPhoneChat,
  parentChat,
  plainPreview,
  recentChats,
  topLevelChats,
} from './nandi-home-model'

/**
 * One place to talk. Without a chat: the home (a composer, Live, Recent).
 * With one: that chat, its own thread of runs with its agent.
 */
export function NandiView({ conversationId }: { conversationId?: string }) {
  return conversationId ? (
    <ChatView key={conversationId} conversationId={conversationId} />
  ) : (
    <NandiHome />
  )
}

/**
 * The composer each chat ends with, in chat mode. `@` lists the person's
 * agents: a message starting `@Researcher …` starts a chat with that
 * agent instead.
 */
function Composer({
  placeholder,
  agentId,
  conversationId = null,
  onSend,
}: {
  placeholder: string
  /** The chat's own agent: mentioning it just continues this chat */
  agentId?: string
  /** The open chat, where an ask to people is kept (`null`: a new one) */
  conversationId?: string | null
  onSend: (text: string, attachments: AttachmentInfo[]) => void
}) {
  const view = useNavigationStore(state => state.current)
  const agents = useAgents().data ?? []
  // People and groups only while the relay is connected: never an error
  const network = useNetworkSnapshot()
  const groups = useGroups()
  const me = useOwnInstanceId()
  const mentions = mentionables(
    agents,
    network.data?.relayConnected ? network.data.members : [],
    groups.data?.connected ? groups.data.groups : [],
    me
  )
  return (
    <AskBox
      className="mx-auto w-full max-w-3xl"
      context={askContextForView(view)}
      placeholder={placeholder}
      onApplyEdit={openEditInStudio}
      fixedMode="chat"
      chat={{
        placeholder,
        mentions,
        onSend: (text, attachments) => {
          const target = mentionTarget(text, mentions)
          if (target && target.message && target.kind === 'person') {
            void askPeople(
              conversationId,
              { kind: 'person', instanceId: target.id },
              target.message
            )
          } else if (target && target.message && target.kind === 'group') {
            void askPeople(
              conversationId,
              { kind: 'group', groupId: target.id },
              target.message
            )
          } else if (target && target.message && target.id === agentId) {
            onSend(target.message, attachments)
          } else if (target && target.message) {
            void startChat(target.id, target.message, attachments)
          } else {
            onSend(text, attachments)
          }
        },
      }}
    />
  )
}

function NandiHome() {
  const { t } = useTranslation()
  const agents = useAgents().data ?? []
  const name = defaultAgentName(agents)
  const chats = useChats().data ?? []
  const live = useLiveRuns().data ?? []
  const quiet = chats.length === 0 && live.length === 0

  return (
    <div className="flex h-full min-h-0 flex-col">
      <ViewHeader
        leading={<NandiMark />}
        title={name}
        subtitle={t('nandiHome.subtitle')}
        actions={
          <Button
            size="sm"
            variant="outline"
            onClick={() =>
              useNavigationStore
                .getState()
                .navigate({ kind: 'agent', agentId: DEFAULT_AGENT })
            }
          >
            <Settings2 />
            {t('nandiHome.settings', { name })}
          </Button>
        }
      />
      {quiet ? (
        <Welcome name={name} />
      ) : (
        <ScrollArea className="min-h-0 flex-1">
          <div className="mx-auto flex w-full max-w-3xl flex-col gap-6 p-4">
            <LiveRunsSection finished={false} />
            <RecentChats agents={agents} />
          </div>
        </ScrollArea>
      )}
      {/* The box at the bottom, like every chat; examples above it */}
      <div className="shrink-0 space-y-3 border-t p-3">
        <Examples onPick={text => void startChat(DEFAULT_AGENT, text)} />
        <Composer
          placeholder={t('nandiHome.composer')}
          onSend={(text, attachments) =>
            void startChat(DEFAULT_AGENT, text, attachments)
          }
        />
      </div>
    </div>
  )
}

/** Nothing going on and no chats yet: Nandi's mark and the question */
function Welcome({ name }: { name: string }) {
  const { t } = useTranslation()
  return (
    <Empty className="min-h-0 flex-1">
      <EmptyHeader>
        <NandiMark className="size-16" />
        <EmptyTitle>{t('nandiHome.composer')}</EmptyTitle>
        <EmptyDescription>{t('nandiHome.welcome', { name })}</EmptyDescription>
      </EmptyHeader>
    </Empty>
  )
}

/**
 * The chats in sections by state: Waiting, Working, Failed, then Done
 * (empty ones hidden). Pinned chats lead their section. Done keeps the
 * newest ten (pinned ones always stay) and folds the rest. Child chats
 * fold under the chat that started them, with their own state.
 */
function RecentChats({ agents }: { agents: readonly AgentInfo[] }) {
  const { t } = useTranslation()
  const chats = useChats().data ?? []
  const pinned = useChatPinsStore(state => state.pinned)
  const sections = groupChatsByState(topLevelChats(chats), pinned)
  if (chats.length === 0) return null

  return (
    <div aria-label={t('nandiHome.states')} className="flex flex-col gap-4">
      {sections.map(section => {
        const { recent, older } =
          section.state === 'done'
            ? recentChats(section.chats, pinned)
            : { recent: section.chats, older: [] }
        const heading = t(`nandiHome.state.${section.state}`)
        return (
          <section key={section.state} aria-label={heading}>
            <h2 className="px-1 pb-1 text-xs font-medium text-muted-foreground">
              {heading}
            </h2>
            <ul className="flex flex-col gap-1">
              {recent.map(chat => (
                <li key={chat.id}>
                  <ChatRow
                    chat={chat}
                    agents={agents}
                    pinned={pinned.includes(chat.id)}
                  />
                  <ChildChats
                    parentId={chat.id}
                    chats={chats}
                    agents={agents}
                  />
                </li>
              ))}
            </ul>
            {older.length > 0 && (
              <Collapsible className="mt-2">
                <CollapsibleTrigger className="group flex items-center gap-1 px-1 text-xs text-muted-foreground hover:text-foreground">
                  <ChevronRight
                    aria-hidden
                    className="size-3.5 transition-transform group-data-[state=open]:rotate-90 rtl:rotate-180"
                  />
                  {t('nandiHome.older', { count: older.length })}
                </CollapsibleTrigger>
                <CollapsibleContent>
                  <ul className="mt-1 flex flex-col gap-1">
                    {older.map(chat => (
                      <li key={chat.id}>
                        <ChatRow chat={chat} agents={agents} pinned={false} />
                        <ChildChats
                          parentId={chat.id}
                          chats={chats}
                          agents={agents}
                        />
                      </li>
                    ))}
                  </ul>
                </CollapsibleContent>
              </Collapsible>
            )}
          </section>
        )
      })}
    </div>
  )
}

export function ChatRow({
  chat,
  agents,
  pinned,
}: {
  chat: ChatSummary
  agents: readonly AgentInfo[]
  pinned: boolean
}) {
  const { t, i18n } = useTranslation()
  const agent =
    agents.find(a => a.id === chat.agentId) ??
    displayAgent(chat.agentId, chat.agentId)
  const label = labelText(chatLabel(chat, agents), t)

  return (
    <div className="flex items-center gap-1 rounded-md border hover:bg-accent">
      <button
        type="button"
        onClick={() =>
          useNavigationStore
            .getState()
            .navigate({ kind: 'nandi', conversationId: chat.id })
        }
        className="flex min-w-0 flex-1 items-center gap-3 px-3 py-2 text-start"
      >
        <AgentMark agent={agent} className="size-6 shrink-0" />
        <span className="flex min-w-0 flex-1 flex-col">
          <span className="truncate text-sm font-medium">{label}</span>
          <span className="truncate text-xs text-muted-foreground">
            {[
              isPhoneChat(chat) ? t('liveWork.origin.phone') : null,
              chat.agentId === DEFAULT_AGENT ? null : agent.name,
              plainPreview(chat.lastMessage),
            ]
              .filter(Boolean)
              .join(' · ')}
          </span>
        </span>
        <ChatStatePill state={chat.state} />
        <span className="shrink-0 text-xs text-muted-foreground">
          {formatRelativeTime(chat.updatedAt, i18n.language)}
        </span>
      </button>
      <Button
        size="icon"
        variant="ghost"
        className="me-1 size-7 shrink-0"
        aria-pressed={pinned}
        aria-label={t(pinned ? 'nandiHome.unpin' : 'nandiHome.pin', {
          name: label,
        })}
        title={t(pinned ? 'nandiHome.unpin' : 'nandiHome.pin', { name: label })}
        onClick={() => useChatPinsStore.getState().toggle(chat.id)}
      >
        {pinned ? <PinOff /> : <Pin />}
      </Button>
    </div>
  )
}

/**
 * One chat with an agent: its runs as they stream, Stop, and a composer.
 * A child chat is watched, not typed into: it says whose work it is.
 */
function ChatView({ conversationId }: { conversationId: string }) {
  const { t } = useTranslation()
  const chats = useChats()
  const agents = useAgents().data ?? []
  const conversation = useConversation(conversationId)
  const agentId = chatAgentId(conversationId, chats.data ?? [])

  useEffect(() => {
    if (!conversation) void loadConversation(conversationId)
  }, [conversationId, conversation])

  if (!agentId) {
    if (chats.isPending) {
      return (
        <div className="flex h-full items-center justify-center">
          <Spinner />
        </div>
      )
    }
    return (
      <Empty className="h-full">
        <EmptyHeader>
          <EmptyTitle>{t('liveWork.gone')}</EmptyTitle>
        </EmptyHeader>
      </Empty>
    )
  }

  const summary = chats.data?.find(chat => chat.id === conversationId)
  const agent =
    agents.find(a => a.id === agentId) ?? displayAgent(agentId, agentId)
  const title = summary
    ? labelText(chatLabel(summary, agents), t)
    : t('nandiHome.untitled')
  const current = conversation?.currentRun ?? null
  const messages = conversation?.messages ?? []
  const child = isChildChat({ id: conversationId })
  const automation = isAutomationChat({ id: conversationId })
  const parent = summary ? parentChat(summary, chats.data ?? []) : null

  return (
    <div className="flex h-full min-h-0 flex-col">
      <ViewHeader
        leading={
          <div className="flex items-center gap-2">
            <Button
              variant="ghost"
              size="icon"
              className="size-7"
              aria-label={t('views.back')}
              onClick={() =>
                useNavigationStore.getState().navigate({ kind: 'nandi' })
              }
            >
              <ArrowLeft className="rtl:rotate-180" />
            </Button>
            <AgentMark agent={agent} className="size-8" />
          </div>
        }
        title={title}
        titleAdornment={current && <LiveBadge status={current.status} />}
        subtitle={agent.name}
        actions={
          current && (
            <div className="flex items-center gap-2">
              {current.status === 'awaitingChildren' && (
                <StopChildrenButton runId={current.id} />
              )}
              <LiveStop runId={current.id} />
            </div>
          )
        }
      />
      <BrowserQuestion />
      {conversation ? (
        <MessageList
          messages={messages}
          assistant={agent}
          working={isWorking(current, messages)}
          quietSteps
          onDecide={(approvalId, decision) =>
            decideApproval(agentId, approvalId, decision)
          }
          empty={
            <Empty className="h-full">
              <EmptyHeader>
                <AgentMark agent={agent} className="size-12" />
                <EmptyTitle>
                  {t('nandiHome.emptyChat', { name: agent.name })}
                </EmptyTitle>
              </EmptyHeader>
            </Empty>
          }
        />
      ) : (
        <div className="flex flex-1 items-center justify-center">
          <Spinner />
        </div>
      )}
      {automation ? (
        <p className="shrink-0 border-t p-3 text-center text-sm text-muted-foreground">
          {t('nandiHome.automationNote')}
        </p>
      ) : child ? (
        <div className="shrink-0 border-t">
          {current && (
            <div className="px-3 pt-3">
              <ChildMessageBox
                conversationId={conversationId}
                agentName={agent.name}
              />
            </div>
          )}
          <WorkFor
            parent={parent}
            parentId={summary?.parentId ?? null}
            agents={agents}
          />
        </div>
      ) : (
        <div className="shrink-0 space-y-3 border-t p-3">
          {conversation && messages.length === 0 && (
            <Examples
              onPick={text => void sendChatMessage(conversationId, text)}
            />
          )}
          <Composer
            placeholder={t('liveWork.reply.placeholder', { name: agent.name })}
            agentId={agentId}
            conversationId={conversationId}
            onSend={(text, attachments) =>
              void sendChatMessage(conversationId, text, attachments)
            }
          />
        </div>
      )}
    </div>
  )
}

/**
 * Where a child chat's composer would be: whose work it is, and the way
 * back. The parent resolves by its ID, so a to-do's thread (`inbox:`, which
 * no chat list holds) still opens.
 */
function WorkFor({
  parent,
  parentId,
  agents,
}: {
  parent: ChatSummary | null
  parentId: string | null
  agents: readonly AgentInfo[]
}) {
  const { t } = useTranslation()
  const view = parentId ? conversationView(parentId) : null
  return (
    <p className="p-3 text-center text-sm text-muted-foreground">
      {view ? (
        <>
          {t('nandiHome.workFor')}{' '}
          <button
            type="button"
            className="font-medium text-foreground underline-offset-4 hover:underline"
            onClick={() => useNavigationStore.getState().navigate(view)}
          >
            {parent
              ? labelText(chatLabel(parent, agents), t)
              : t('nandiHome.workForThread')}
          </button>
        </>
      ) : (
        t('nandiHome.workForGone')
      )}
    </p>
  )
}

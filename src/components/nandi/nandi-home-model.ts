/**
 * The Nandi home: one place to talk. Which chats it shows under Recent
 * (pinned ones stay, then the newest, ten in all; the rest are older) and
 * how a chat is named. Pure; `NandiHomeView` renders it.
 */
import type { AgentInfo, ChatState, ChatSummary } from '@/lib/bindings'
import type { LiveLabel } from '@/components/live-runs/live-run-model'
import type { View } from '@/store/navigation-store'

/** Chats under Recent; the rest are in History */
export const RECENT_LIMIT = 10

/** An agent's long-lived chat (`agent:<id>`), from before chats were separate */
export function isLongChat(chat: Pick<ChatSummary, 'id' | 'agentId'>): boolean {
  return chat.id === `agent:${chat.agentId}`
}

/** Its title; untitled, "Earlier chats with Nandi" or "New chat" */
export function chatLabel(
  chat: Pick<ChatSummary, 'id' | 'agentId' | 'title'>,
  agents: readonly AgentInfo[]
): LiveLabel {
  if (chat.title.trim()) return { text: chat.title.trim() }
  if (isLongChat(chat)) {
    const name = agents.find(a => a.id === chat.agentId)?.name || chat.agentId
    return { key: 'nandiHome.longChat', values: { name } }
  }
  return { key: 'nandiHome.untitled' }
}

/**
 * Recent: the pinned chats first, then the newest, `limit` in all (pinned
 * ones always stay); older: the rest, newest first
 */
export function recentChats(
  chats: readonly ChatSummary[],
  pinned: readonly string[],
  limit = RECENT_LIMIT
): { recent: ChatSummary[]; older: ChatSummary[] } {
  const newest = [...chats].sort((a, b) => b.updatedAt - a.updatedAt)
  const pins = newest.filter(chat => pinned.includes(chat.id))
  const rest = newest.filter(chat => !pinned.includes(chat.id))
  const room = Math.max(0, limit - pins.length)
  return { recent: [...pins, ...rest.slice(0, room)], older: rest.slice(room) }
}

/** The agent a chat is with: its row's agent, or the one in its ID */
export function chatAgentId(
  conversationId: string,
  chats: readonly ChatSummary[]
): string | null {
  const listed = chats.find(chat => chat.id === conversationId)
  if (listed) return listed.agentId
  return conversationId.startsWith('agent:')
    ? conversationId.slice('agent:'.length)
    : null
}

/** Chats whose title or last message has `search` in it (any case) */
export function searchChats(
  chats: readonly ChatSummary[],
  search: string | undefined
): ChatSummary[] {
  const query = search?.trim().toLowerCase() ?? ''
  const newest = [...chats].sort((a, b) => b.updatedAt - a.updatedAt)
  if (!query) return newest
  return newest.filter(chat =>
    [chat.title, chat.lastMessage ?? ''].some(text =>
      text.toLowerCase().includes(query)
    )
  )
}

/** A preview stays one short line */
const MAX_PREVIEW = 140

/**
 * A chat's last message as one line of plain text: Markdown emphasis,
 * code marks, headings, list markers and quotes dropped, links and images
 * kept as their text
 */
export function plainPreview(markdown: string | null): string {
  if (!markdown) return ''
  const text = markdown
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/^\s{0,3}(#{1,6}\s+|>\s?|[-*+]\s+|\d+[.)]\s+)/gm, '')
    .replace(/(\*\*|__)(.+?)\1/g, '$2')
    .replace(/(^|[^\w*])\*(\S(?:.*?\S)?)\*(?!\w)/g, '$1$2')
    .replace(/(^|[^\w])_(\S(?:.*?\S)?)_(?!\w)/g, '$1$2')
    .replace(/~~(.+?)~~/g, '$1')
    .replace(/`+([^`]*)`+/g, '$1')
    .replace(/\s+/g, ' ')
    .trim()
  return text.length > MAX_PREVIEW ? `${text.slice(0, MAX_PREVIEW - 1)}…` : text
}

/** A chat asked from the person's paired phone (`phone:<device>:<id>`) */
export function isPhoneChat(chat: Pick<ChatSummary, 'id'>): boolean {
  return chat.id.startsWith('phone:')
}

/** The sections a chat list is grouped in, what needs the person first */
export const CHAT_STATE_ORDER: readonly ChatState[] = [
  'waiting',
  'working',
  'failed',
  'done',
]

/**
 * `chats` in one section per state, `CHAT_STATE_ORDER`, empty ones left
 * out. Inside a section the pinned chats come first, then the newest.
 */
export function groupChatsByState(
  chats: readonly ChatSummary[],
  pinned: readonly string[]
): { state: ChatState; chats: ChatSummary[] }[] {
  const newest = [...chats].sort((a, b) => b.updatedAt - a.updatedAt)
  return CHAT_STATE_ORDER.map(state => {
    const own = newest.filter(chat => chat.state === state)
    return {
      state,
      chats: [
        ...own.filter(chat => pinned.includes(chat.id)),
        ...own.filter(chat => !pinned.includes(chat.id)),
      ],
    }
  }).filter(section => section.chats.length > 0)
}

/** The child chat a `delegate_to_agent` call started (`child:<call id>`) */
export function childChatId(callId: string): string {
  return `child:${callId}`
}

/**
 * The child chat that `callId`'s `delegate_to_agent` call gave work to: its
 * own (`child:<call id>`), or a chat a follow-up call continued
 */
export function chatForCall(
  chats: readonly ChatSummary[],
  callId: string
): ChatSummary | undefined {
  return chats.find(
    chat => chat.id === childChatId(callId) || chat.callIds.includes(callId)
  )
}

/** A chat one of the person's agents started for a task (watch-only) */
export function isChildChat(chat: Pick<ChatSummary, 'id'>): boolean {
  return chat.id.startsWith('child:')
}

/**
 * The chats a list starts from: the person's own, and a child whose
 * parent isn't listed any more (so it never disappears)
 */
export function topLevelChats(chats: readonly ChatSummary[]): ChatSummary[] {
  const ids = new Set(chats.map(chat => chat.id))
  return chats.filter(chat => !chat.parentId || !ids.has(chat.parentId))
}

/** `parentId`'s child chats, oldest first (the order they were asked) */
export function childChats(
  chats: readonly ChatSummary[],
  parentId: string
): ChatSummary[] {
  return chats
    .filter(chat => chat.parentId === parentId)
    .sort((a, b) => a.createdAt - b.createdAt)
}

/** The chat `chat` works for, when it's a child and its parent is listed */
export function parentChat(
  chat: Pick<ChatSummary, 'parentId'>,
  chats: readonly ChatSummary[]
): ChatSummary | null {
  if (!chat.parentId) return null
  return chats.find(other => other.id === chat.parentId) ?? null
}

/** Conversations the person types in (a reply goes to their own run) */
const TYPED_PREFIXES = ['agent:', 'chat:', 'child:', 'inbox:', 'intake:']

/** Whether the person can reply in this conversation. Pure. */
export function isTypedConversation(conversationId: string): boolean {
  return TYPED_PREFIXES.some(prefix => conversationId.startsWith(prefix))
}

/**
 * The screen that shows a conversation, or `null` when none does (email,
 * calendar and task conversations have no chat screen). Trigger and workflow
 * conversations open read-only in Nandi's chat view. Pure.
 */
export function conversationView(conversationId: string): View | null {
  if (conversationId.startsWith('inbox:')) {
    return { kind: 'inbox-thread', conversationId }
  }
  if (conversationId.startsWith('intake:')) {
    return { kind: 'intake-thread', conversationId }
  }
  return ['agent:', 'chat:', 'child:', 'trigger:', 'workflow:'].some(
    prefix => conversationId.startsWith(prefix)
  )
    ? { kind: 'nandi', conversationId }
    : null
}

/**
 * What a trigger (`trigger:<id>`) or a workflow run (`workflow:<run id>`)
 * did, titled with its name: read here, never typed into
 */
export function isAutomationChat(chat: Pick<ChatSummary, 'id'>): boolean {
  return chat.id.startsWith('trigger:') || chat.id.startsWith('workflow:')
}

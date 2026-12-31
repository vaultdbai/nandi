import { describe, expect, it } from 'vitest'
import type { AgentInfo, ChatSummary } from '@/lib/bindings'
import {
  chatAgentId,
  chatForCall,
  chatLabel,
  childChatId,
  childChats,
  conversationView,
  isTypedConversation,
  groupChatsByState,
  isAutomationChat,
  isChildChat,
  isLongChat,
  isPhoneChat,
  parentChat,
  plainPreview,
  recentChats,
  searchChats,
  topLevelChats,
} from './nandi-home-model'

const chat = (id: string, updatedAt: number, over = {}): ChatSummary => ({
  id,
  agentId: 'nandi',
  title: '',
  createdAt: 0,
  updatedAt,
  lastMessage: null,
  state: 'done',
  parentId: null,
  callIds: [],
  ...over,
})

const nandi = { id: 'nandi', name: 'Nandi' } as AgentInfo

describe('recentChats', () => {
  it('keeps the newest, ten in all, the rest older', () => {
    const chats = Array.from({ length: 12 }, (_, i) => chat(`c${i}`, i))
    const { recent, older } = recentChats(chats, [])
    expect(recent.map(c => c.id)).toEqual([
      'c11',
      'c10',
      'c9',
      'c8',
      'c7',
      'c6',
      'c5',
      'c4',
      'c3',
      'c2',
    ])
    expect(older.map(c => c.id)).toEqual(['c1', 'c0'])
  })

  it('puts pinned chats first and keeps them however old', () => {
    const chats = [chat('old', 1), chat('a', 5), chat('b', 4), chat('c', 3)]
    const { recent, older } = recentChats(chats, ['old'], 3)
    expect(recent.map(c => c.id)).toEqual(['old', 'a', 'b'])
    expect(older.map(c => c.id)).toEqual(['c'])
  })
})

describe('chatLabel', () => {
  it('is the title, or names the long chat, or a new chat', () => {
    expect(chatLabel(chat('chat:1', 0, { title: ' Bills ' }), [nandi])).toEqual(
      { text: 'Bills' }
    )
    expect(chatLabel(chat('agent:nandi', 0), [nandi])).toEqual({
      key: 'nandiHome.longChat',
      values: { name: 'Nandi' },
    })
    expect(chatLabel(chat('chat:2', 0), [nandi])).toEqual({
      key: 'nandiHome.untitled',
    })
  })
})

describe('isLongChat and chatAgentId', () => {
  it('reads the agent of a chat', () => {
    expect(isLongChat(chat('agent:nandi', 0))).toBe(true)
    expect(isLongChat(chat('chat:1', 0))).toBe(false)
    const chats = [chat('chat:1', 0, { agentId: 'writer' })]
    expect(chatAgentId('chat:1', chats)).toBe('writer')
    expect(chatAgentId('agent:reader', chats)).toBe('reader')
    expect(chatAgentId('chat:unknown', chats)).toBeNull()
  })
})

describe('searchChats', () => {
  it('finds chats by title or last message, newest first', () => {
    const chats = [
      chat('a', 1, { title: 'Pay the bills' }),
      chat('b', 3, { lastMessage: 'The BILL is paid' }),
      chat('c', 2, { title: 'Trip' }),
    ]
    expect(searchChats(chats, 'bill').map(c => c.id)).toEqual(['b', 'a'])
    expect(searchChats(chats, '  ').map(c => c.id)).toEqual(['b', 'c', 'a'])
    expect(searchChats(chats, undefined)).toHaveLength(3)
  })
})

describe('plainPreview', () => {
  it('reads Markdown as one line of plain text', () => {
    expect(
      plainPreview(
        '**Morning digest, Thu 2026-11-26**\n1. **Do now:** pay the _gas_ bill\n- see [the bill](https://x.test/b) and `invoice.pdf`'
      )
    ).toBe(
      'Morning digest, Thu 2026-11-26 Do now: pay the gas bill see the bill and invoice.pdf'
    )
    expect(plainPreview('# Title\n> quoted ~~old~~')).toBe('Title quoted old')
    expect(plainPreview('snake_case_name stays')).toBe('snake_case_name stays')
    expect(plainPreview(null)).toBe('')
    expect(plainPreview('x'.repeat(300))).toHaveLength(140)
  })
})

describe('isPhoneChat', () => {
  it('is a chat asked from a paired phone', () => {
    expect(isPhoneChat({ id: 'phone:device.1:abc' })).toBe(true)
    expect(isPhoneChat({ id: 'chat:abc' })).toBe(false)
  })
})

describe('groupChatsByState', () => {
  it('orders the sections waiting, working, failed, done and drops empty ones', () => {
    const chats = [
      chat('a', 1, { state: 'done' }),
      chat('b', 2, { state: 'waiting' }),
      chat('c', 3, { state: 'failed' }),
      chat('d', 4, { state: 'done' }),
    ]
    const groups = groupChatsByState(chats, [])
    expect(groups.map(g => g.state)).toEqual(['waiting', 'failed', 'done'])
    expect(groups.map(g => g.chats.map(c => c.id))).toEqual([
      ['b'],
      ['c'],
      ['d', 'a'],
    ])
  })

  it('keeps pinned chats first inside their own section only', () => {
    const chats = [
      chat('new', 9, { state: 'working' }),
      chat('old', 1, { state: 'working' }),
      chat('pin', 0, { state: 'working' }),
      chat('other', 5, { state: 'done' }),
    ]
    const groups = groupChatsByState(chats, ['pin', 'other'])
    expect(groups[0]?.chats.map(c => c.id)).toEqual(['pin', 'new', 'old'])
    expect(groups[1]?.chats.map(c => c.id)).toEqual(['other'])
  })

  it('has no sections for no chats', () => {
    expect(groupChatsByState([], [])).toEqual([])
  })
})

describe('child chats', () => {
  const child = (
    id: string,
    parentId: string | null,
    createdAt: number
  ): ChatSummary => ({
    id,
    agentId: 'nandi',
    title: id,
    createdAt,
    updatedAt: createdAt,
    lastMessage: null,
    state: 'done',
    parentId,
    callIds: [],
  })
  const top = child('chat:top', null, 1)
  const b = child('child:b', 'chat:top', 3)
  const orphan = child('child:orphan', 'chat:gone', 5)
  const chats = [
    top,
    b,
    child('child:a', 'chat:top', 2),
    child('child:deep', 'child:a', 4),
    orphan,
  ]

  it('lists the person’s own chats on top, and orphans with them', () => {
    expect(topLevelChats(chats).map(c => c.id)).toEqual([
      'chat:top',
      'child:orphan',
    ])
  })

  it('nests children under their parent in the order they were asked', () => {
    expect(childChats(chats, 'chat:top').map(c => c.id)).toEqual([
      'child:a',
      'child:b',
    ])
    expect(childChats(chats, 'child:a').map(c => c.id)).toEqual(['child:deep'])
    expect(childChats(chats, 'child:deep')).toEqual([])
  })

  it('finds a child’s parent and names a call’s child chat', () => {
    expect(parentChat(b, chats)?.id).toBe('chat:top')
    expect(parentChat(top, chats)).toBeNull()
    expect(parentChat(orphan, chats)).toBeNull()
    expect(childChatId('call-1')).toBe('child:call-1')
    expect(isChildChat({ id: 'child:call-1' })).toBe(true)
    expect(isAutomationChat({ id: 'trigger:t1' })).toBe(true)
    expect(isAutomationChat({ id: 'workflow:r1:a' })).toBe(true)
    expect(isAutomationChat({ id: 'agent:nandi' })).toBe(false)
    expect(isChildChat({ id: 'chat:x' })).toBe(false)
  })

  it('finds the chat a call gave work to, even a continued one', () => {
    const first = {
      ...child('child:call-1', 'chat:top', 2),
      callIds: ['call-1', 'call-7'],
    }
    const other = child('child:call-2', 'chat:top', 3)
    const all = [top, first, other]
    // Its own call, a follow-up call that continued it, and one with no chat
    expect(chatForCall(all, 'call-1')?.id).toBe('child:call-1')
    expect(chatForCall(all, 'call-7')?.id).toBe('child:call-1')
    expect(chatForCall(all, 'call-2')?.id).toBe('child:call-2')
    expect(chatForCall(all, 'call-9')).toBeUndefined()
  })
})

describe('conversationView', () => {
  it('opens each conversation kind in the screen that shows it', () => {
    expect(conversationView('chat:x')).toEqual({
      kind: 'nandi',
      conversationId: 'chat:x',
    })
    expect(conversationView('agent:nandi')).toEqual({
      kind: 'nandi',
      conversationId: 'agent:nandi',
    })
    expect(conversationView('child:c1')).toEqual({
      kind: 'nandi',
      conversationId: 'child:c1',
    })
    expect(conversationView('inbox:assignment:t1')).toEqual({
      kind: 'inbox-thread',
      conversationId: 'inbox:assignment:t1',
    })
    expect(conversationView('intake:q')).toEqual({
      kind: 'intake-thread',
      conversationId: 'intake:q',
    })
  })

  it('has no screen for conversations no chat shows', () => {
    expect(conversationView('calendar:c1')).toBeNull()
    expect(conversationView('email:c1')).toBeNull()
    expect(conversationView('task:t1')).toBeNull()
  })
})

describe('conversation kinds', () => {
  it('opens trigger and workflow conversations read-only in Nandi', () => {
    expect(conversationView('trigger:t1')).toEqual({
      kind: 'nandi',
      conversationId: 'trigger:t1',
    })
    expect(conversationView('workflow:r1:writer')).toEqual({
      kind: 'nandi',
      conversationId: 'workflow:r1:writer',
    })
  })

  it('lets the person type only in their own chats', () => {
    for (const id of [
      'agent:a',
      'chat:x',
      'child:c',
      'inbox:a:1',
      'intake:q',
    ]) {
      expect(isTypedConversation(id)).toBe(true)
    }
    for (const id of ['trigger:t', 'workflow:r:a', 'email:c', 'task:t']) {
      expect(isTypedConversation(id)).toBe(false)
    }
  })
})

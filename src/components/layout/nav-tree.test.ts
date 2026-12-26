import { describe, expect, it } from 'vitest'
import {
  DEFAULT_AGENT,
  type AgentInfo,
  type RunSummary,
  type ChatSummary,
} from '@/lib/bindings'
import {
  activePath,
  buildNavTree,
  CHAT_LIMIT,
  findNode,
  LIST_LIMIT,
  parentOf,
  viewContains,
  visibleIds,
  type NavNode,
  type NavTreeInput,
} from './nav-tree'

const agent = (
  id: string,
  status: AgentInfo['status'] = 'idle'
): AgentInfo => ({
  id,
  name: (id[0]?.toUpperCase() ?? '') + id.slice(1),
  description: '',
  agentMdPath: '',
  status,
  currentTask: null,
  origin: { kind: 'local' },
  kind: 'local',
})

const chat = (id: string, updatedAt: number): ChatSummary => ({
  id,
  agentId: DEFAULT_AGENT,
  title: `Chat ${id}`,
  createdAt: 0,
  updatedAt,
  lastMessage: null,
  state: 'done',
  parentId: null,
  callIds: [],
})

const input = (overrides: Partial<NavTreeInput> = {}): NavTreeInput => ({
  inboxCount: 0,
  agents: [],
  chats: [],
  attention: {},
  ...overrides,
})

const ids = (nodes: NavNode[] | undefined) => nodes?.map(n => n.id)

describe('buildNavTree', () => {
  it('lists what people come for, then Library, Network and Settings apart', () => {
    const tree = buildNavTree(input({ inboxCount: 3 }))
    expect(ids(tree)).toEqual([
      'nandi',
      'automations',
      'agents',
      'history',
      'library',
      'network',
      'settings',
    ])
    // The Inbox is under Nandi with its count, also on Nandi (it opens it)
    const inbox = findNode(tree, 'nandi:inbox')
    expect(inbox).toMatchObject({ badge: 3, view: { kind: 'inbox' } })
    expect(findNode(tree, 'nandi')).toMatchObject({
      badge: 3,
      badgeView: { kind: 'inbox' },
    })
    const quiet = buildNavTree(input())
    expect(findNode(quiet, 'nandi:inbox')?.badge).toBeUndefined()
    expect(findNode(quiet, 'nandi')?.badge).toBeUndefined()
    // History holds past decisions and the audit log
    expect(ids(findNode(tree, 'history')?.children)).toEqual([
      'history:decisions',
      'history:audit',
    ])
    // Library starts the group at the bottom
    expect(tree.filter(node => node.apart).map(node => node.id)).toEqual([
      'library',
    ])
  })

  it('has the Inbox, My notes, New chat and the newest five chats under Nandi', () => {
    const chats = Array.from({ length: CHAT_LIMIT + 2 }, (_, i) =>
      chat(`c${i}`, i)
    )
    const nandi = findNode(buildNavTree(input({ chats })), 'nandi')?.children
    expect(ids(nandi)).toEqual([
      'nandi:inbox',
      'nandi:notes',
      'nandi:new',
      'chat:c6',
      'chat:c5',
      'chat:c4',
      'chat:c3',
      'chat:c2',
    ])
    expect(nandi?.[3]).toMatchObject({
      label: { text: 'Chat c6' },
      view: { kind: 'nandi', conversationId: 'c6' },
    })
    // With no chats yet: the Inbox, My notes and New chat
    expect(ids(findNode(buildNavTree(input()), 'nandi')?.children)).toEqual([
      'nandi:inbox',
      'nandi:notes',
      'nandi:new',
    ])
  })

  it('folds child chats under the chat that started them, with their state', () => {
    const chats: ChatSummary[] = [
      chat('c1', 1),
      { ...chat('child:a', 5), parentId: 'c1', state: 'working' },
      { ...chat('child:b', 6), parentId: 'child:a', state: 'waiting' },
    ]
    const nandi = findNode(buildNavTree(input({ chats })), 'nandi')?.children
    const ids = nandi?.map(n => n.id) ?? []
    // Only the person's own chat is listed at the top
    expect(ids).toContain('chat:c1')
    expect(ids).not.toContain('chat:child:a')
    const parent = nandi?.find(n => n.id === 'chat:c1')
    expect(parent?.children?.map(n => [n.id, n.dot])).toEqual([
      ['chat:child:a', 'busy'],
    ])
    expect(parent?.children?.[0]?.children?.map(n => [n.id, n.dot])).toEqual([
      ['chat:child:b', 'waiting'],
    ])
  })

  it('lists the live work under Nandi, after New chat, named for its agent', () => {
    const base = {
      agentId: 'writer',
      conversationId: 'agent:writer',
      input: '',
      summary: null,
      startedAt: 0,
      endedAt: null,
      inputTokens: 0,
      outputTokens: 0,
      costUsd: null,
      model: null,
      sourceType: 'user',
      sourceId: null,
      sourceLabel: null,
      priority: 100,
      queuedAt: null,
      parentRunId: null,
      compactionSummary: null,
    } satisfies Omit<RunSummary, 'id' | 'status'>
    const live: RunSummary[] = [
      { ...base, id: 'w', status: 'awaitingApproval' },
      { ...base, id: 'r', status: 'running', agentId: 'gone' },
      { ...base, id: 'f', status: 'completed' },
    ]
    const agents = [agent('writer')]
    const ask = findNode(buildNavTree(input({ live, agents })), 'nandi')
    expect(ids(ask?.children)).toEqual([
      'nandi:inbox',
      'nandi:notes',
      'nandi:new',
      'live:w',
      'live:r',
    ])
    expect(ask?.children?.[3]).toMatchObject({
      label: { text: 'Writer' },
      view: { kind: 'live-run', runId: 'w' },
      dot: 'waiting',
    })
    expect(ask?.children?.[4]).toMatchObject({
      label: { text: 'gone' },
      dot: 'busy',
    })
  })

  it('lists each agent, busy ones first, with nothing under it', () => {
    const agents = [
      agent('zed'),
      agent('amy'),
      agent('bob', 'running'),
      agent('cat', 'waitingApproval'),
      ...Array.from({ length: LIST_LIMIT }, (_, i) => agent(`x${i}`)),
    ]
    const list =
      findNode(buildNavTree(input({ agents })), 'agents')?.children ?? []
    expect(ids(list.slice(0, 3))).toEqual([
      'agent:cat',
      'agent:bob',
      'agent:amy',
    ])
    expect(list.slice(0, 2).map(n => n.dot)).toEqual(['waiting', 'busy'])
    expect(list.every(n => n.children === undefined)).toBe(true)
    expect(list).toHaveLength(LIST_LIMIT + 1)
    expect(list.at(-1)?.id).toBe('agents:all')
  })

  it('gives Nandi its own item, by its name and status, never under Agents', () => {
    const nandi: AgentInfo = {
      ...agent(DEFAULT_AGENT, 'running'),
      name: 'My Nandi',
      kind: 'default',
    }
    const agents = [
      nandi,
      agent('amy'),
      ...Array.from({ length: LIST_LIMIT }, (_, i) => agent(`x${i}`)),
    ]
    const tree = buildNavTree(input({ agents }))
    expect(findNode(tree, 'nandi')).toMatchObject({
      id: 'nandi',
      label: { text: 'My Nandi' },
      view: { kind: 'nandi' },
      dot: 'busy',
    })
    // Nandi keeps the Inbox and My notes
    expect(ids(findNode(tree, 'nandi')?.children)).toEqual([
      'nandi:inbox',
      'nandi:notes',
      'nandi:new',
    ])
    const list = findNode(tree, 'agents')?.children ?? []
    expect(ids(list)).not.toContain(`agent:${DEFAULT_AGENT}`)
    expect(list).toHaveLength(LIST_LIMIT + 1)
    // All agents counts the person's own: amy and the x's
    expect(list.at(-1)?.label).toEqual({
      key: 'nav.tree.allAgents',
      values: { count: LIST_LIMIT + 1 },
    })
    // Before the agents load, the item still reads Nandi
    expect(findNode(buildNavTree(input()), 'nandi')?.label).toEqual({
      text: 'Nandi',
    })
  })

  it('has Workflows and Triggers under Automations; Library, Network and Settings stand alone', () => {
    const tree = buildNavTree(input())
    expect(ids(findNode(tree, 'automations')?.children)).toEqual([
      'automations:workflows',
      'automations:triggers',
    ])
    for (const page of ['library', 'network', 'settings']) {
      expect(findNode(tree, page)?.children).toBeUndefined()
    }
  })

  it('sets New chat apart from the chats', () => {
    const ask = findNode(
      buildNavTree(input({ chats: [chat('c', 1)] })),
      'nandi'
    )
    const [, , create, first] = ask?.children ?? []
    expect(create?.create).toBe(true)
    expect(first?.create).toBeUndefined()
  })

  it('dots Settings when a section needs attention', () => {
    expect(
      findNode(buildNavTree(input({ attention: { models: true } })), 'settings')
        ?.dot
    ).toBe('attention')
    expect(findNode(buildNavTree(input()), 'settings')?.dot).toBeUndefined()
  })

  it('is never more than two levels deep', () => {
    const tree = buildNavTree(
      input({ agents: [agent('amy')], chats: [chat('c', 1)] })
    )
    const depth = (nodes: NavNode[] | undefined): number =>
      nodes?.length ? 1 + Math.max(...nodes.map(n => depth(n.children))) : 0
    expect(depth(tree)).toBe(2)
  })
})

describe('the active node', () => {
  const tree = buildNavTree(
    input({ agents: [agent('amy')], chats: [chat('c1', 1)] })
  )

  it('is the deepest node holding the view', () => {
    expect(
      activePath(tree, { kind: 'agent', agentId: 'amy', tab: 'runs' })
    ).toEqual(['agents', 'agent:amy'])
    // The audit log is History's
    expect(
      activePath(tree, { kind: 'settings', section: 'logs', logTab: 'llm' })
    ).toEqual(['history', 'history:audit'])
    expect(activePath(tree, { kind: 'settings', section: 'models' })).toEqual([
      'settings',
    ])
    // My notes and the Inbox are under Nandi
    expect(activePath(tree, { kind: 'notes' })).toEqual([
      'nandi',
      'nandi:notes',
    ])
    expect(activePath(tree, { kind: 'inbox' })).toEqual([
      'nandi',
      'nandi:inbox',
    ])
    // The home is Nandi itself, never its New chat row
    expect(activePath(tree, { kind: 'nandi' })).toEqual(['nandi'])
    expect(activePath(tree, { kind: 'nandi', conversationId: 'c1' })).toEqual([
      'nandi',
      'chat:c1',
    ])
  })

  it('is nothing for views outside the tree', () => {
    expect(activePath(tree, { kind: 'onboarding' })).toEqual([])
    // An agent not in the list lights nothing below Agents
    expect(activePath(tree, { kind: 'agent', agentId: 'zed' })).toEqual([])
  })

  it('compares only the fields the node sets', () => {
    expect(
      viewContains(
        { kind: 'library' },
        { kind: 'library', tab: 'browse', filter: 'tools' }
      )
    ).toBe(true)
    expect(
      viewContains(
        { kind: 'library', tab: 'installed' },
        { kind: 'library', tab: 'browse' }
      )
    ).toBe(false)
  })
})

describe('keyboard order', () => {
  const tree = buildNavTree(input({ agents: [agent('amy')] }))

  it('walks open branches only', () => {
    expect(visibleIds(tree, new Set())).toHaveLength(7)
    expect(visibleIds(tree, new Set(['agents'])).slice(2, 5)).toEqual([
      'agents',
      'agent:amy',
      'history',
    ])
  })

  it('knows each node’s parent', () => {
    expect(parentOf(tree, 'agent:amy')).toBe('agents')
    expect(parentOf(tree, 'agents')).toBeNull()
  })
})

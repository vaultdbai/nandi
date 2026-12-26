import { describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen } from '@/test/test-utils'
import { commands } from '@/lib/tauri-bindings'
import type { ChatSummary } from '@/lib/bindings'
import { useNavigationStore } from '@/store/navigation-store'
import { ChildChatCard, ChildChats } from './ChildChats'
import { NandiView } from './NandiView'

const chat = (over: Partial<ChatSummary>): ChatSummary => ({
  id: 'chat:top',
  agentId: 'nandi',
  title: 'Plan the trip',
  createdAt: 1,
  updatedAt: 1,
  lastMessage: null,
  state: 'waiting',
  parentId: null,
  callIds: [],
  ...over,
})

const flights = chat({
  id: 'child:call-1',
  agentId: 'travel',
  title: 'research: flights to Pune',
  createdAt: 2,
  state: 'working',
  parentId: 'chat:top',
})

describe('ChildChatCard', () => {
  it('shows the child’s agent, title and live state, and opens it', async () => {
    const user = userEvent.setup()
    render(<ChildChatCard chat={flights} agents={[]} />)
    expect(screen.getByText('research: flights to Pune')).toBeInTheDocument()
    expect(screen.getByText('Working')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Open chat' }))
    expect(useNavigationStore.getState().current).toEqual({
      kind: 'nandi',
      conversationId: 'child:call-1',
    })
  })
})

describe('ChildChatCard stop', () => {
  it('stops a working child from its card, and offers no stop once done', async () => {
    const user = userEvent.setup()
    const { unmount } = render(<ChildChatCard chat={flights} agents={[]} />)
    await user.click(screen.getByRole('button', { name: 'Stop' }))
    expect(commands.stopChildChat).toHaveBeenCalledWith('child:call-1')
    unmount()
    render(<ChildChatCard chat={{ ...flights, state: 'done' }} agents={[]} />)
    expect(screen.queryByRole('button', { name: 'Stop' })).toBeNull()
  })
})

describe('ChildChatCard approvals', () => {
  it('shows the child’s waiting approval as the same card, answered here', async () => {
    const user = userEvent.setup()
    render(
      <ChildChatCard
        chat={flights}
        agents={[]}
        approvals={[
          {
            id: 'ap-1',
            agentId: 'travel',
            runId: 'r-child',
            conversationId: 'child:call-1',
            tool: 'shell',
            args: { cmd: 'ls' },
            createdAt: Date.now(),
            expiresAt: null,
          },
        ]}
      />
    )
    expect(screen.getByTestId('approval-card')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Approve' }))
    expect(commands.approveAction).toHaveBeenCalledWith(
      'travel',
      'ap-1',
      'approved'
    )
  })
})

describe('ChildChats', () => {
  it('folds a chat’s children until asked', async () => {
    const user = userEvent.setup()
    render(
      <ChildChats parentId="chat:top" chats={[chat({}), flights]} agents={[]} />
    )
    const fold = screen.getByRole('button', { name: '1 child chat' })
    expect(screen.queryByText('research: flights to Pune')).toBeNull()
    await user.click(fold)
    expect(screen.getByText('research: flights to Pune')).toBeInTheDocument()
  })

  it('shows nothing for a chat with no children', () => {
    const { container } = render(
      <ChildChats parentId="chat:top" chats={[chat({})]} agents={[]} />
    )
    expect(container).toBeEmptyDOMElement()
  })
})

describe('a child chat', () => {
  it('is watched, not typed into, and links back to its parent', async () => {
    vi.mocked(commands.listChats).mockResolvedValue({
      status: 'ok',
      data: [chat({}), flights],
    })
    const user = userEvent.setup()
    render(<NandiView conversationId="child:call-1" />)
    expect(
      await screen.findByText('This chat is work for', { exact: false })
    ).toBeInTheDocument()
    expect(screen.queryByPlaceholderText(/reply/i)).toBeNull()
    expect(screen.queryByRole('textbox')).toBeNull()
    await user.click(screen.getByRole('button', { name: 'Plan the trip' }))
    expect(useNavigationStore.getState().current).toEqual({
      kind: 'nandi',
      conversationId: 'chat:top',
    })
  })
})

import { describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/test-utils'
import { AskComposer } from './AskComposer'

vi.mock('@/lib/client', () => ({
  client: { supports: { attachments: false } },
  isDesktop: () => false,
}))

describe('AskComposer', () => {
  it('clears once the message is sent', async () => {
    const onSend = vi.fn(() => Promise.resolve(true))
    render(<AskComposer placeholder="Message" onSend={onSend} />)
    const box = screen.getByRole('textbox')
    await userEvent.type(box, 'Review my PR{Enter}')
    expect(onSend).toHaveBeenCalledWith('Review my PR', [])
    await waitFor(() => expect(box).toHaveValue(''))
  })

  it('gives the text back when the send fails, never dropping it', async () => {
    const onSend = vi.fn(() => Promise.resolve(false))
    render(<AskComposer placeholder="Message" onSend={onSend} />)
    const box = screen.getByRole('textbox')
    await userEvent.type(box, 'Review my PR{Enter}')
    expect(onSend).toHaveBeenCalledOnce()
    await waitFor(() => expect(box).toHaveValue('Review my PR'))
  })
})

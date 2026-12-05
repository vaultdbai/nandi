/**
 * Steering and stopping child chats (`a2a::child_control`): what the UI
 * decides before it calls Rust. Pure.
 */
import type { ChatState } from '@/lib/bindings'

/** The longest message a child chat takes (`MAX_MESSAGE_CHARS`) */
export const MAX_CHILD_MESSAGE = 8000

/** The text to send, trimmed, or null when it can't be sent */
export function childMessage(text: string): string | null {
  const message = text.trim()
  return message && message.length <= MAX_CHILD_MESSAGE ? message : null
}

/** Whether a child chat is still working (so it can be stopped or told) */
export function childIsLive(state: ChatState): boolean {
  return state === 'working' || state === 'waiting'
}

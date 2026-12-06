import { describe, expect, it } from 'vitest'
import {
  childIsLive,
  childMessage,
  MAX_CHILD_MESSAGE,
} from './child-control-model'

describe('child-control-model', () => {
  it('sends trimmed text, never an empty or too long one', () => {
    expect(childMessage('  only the abstract \n')).toBe('only the abstract')
    expect(childMessage('   ')).toBeNull()
    expect(childMessage('x'.repeat(MAX_CHILD_MESSAGE + 1))).toBeNull()
  })

  it('treats working and waiting chats as live', () => {
    expect(childIsLive('working')).toBe(true)
    expect(childIsLive('waiting')).toBe(true)
    expect(childIsLive('done')).toBe(false)
    expect(childIsLive('failed')).toBe(false)
  })
})

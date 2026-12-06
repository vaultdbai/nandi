import { describe, expect, it } from 'vitest'
import { networkSnapshot } from './task-fixtures'
import { readableInput } from './delegation-thread-model'
import { agentLabel, agentName, memberName } from './task-utils'

describe('agentLabel', () => {
  it('names the member, never the device ID', () => {
    expect(agentLabel('papers', 'Peer Person')).toBe('papers · Peer Person')
    expect(agentLabel('papers', null)).toBe('papers')
  })
})

describe('agentName', () => {
  const mine = [{ id: 'nandi', name: 'Nandi' }]

  it('never shows the instance ID of a card', () => {
    expect(agentName('desktop-q2hvhvb-1e161e92/nandi', null, mine)).toBe(
      'Nandi'
    )
    expect(agentName('desktop-q2hvhvb-1e161e92/papers', null, mine)).toBe(
      'papers'
    )
  })

  it('names my own agents only when no member is named', () => {
    expect(agentName('nandi', null, mine)).toBe('Nandi')
    expect(agentName('peer/nandi', 'Priya', mine)).toBe('nandi')
  })
})

describe('readableInput', () => {
  it('shows text as text, anything else as JSON', () => {
    expect(readableInput('hello')).toBe('hello')
    expect(readableInput({ text: 'Say hello' })).toBe('Say hello')
    expect(readableInput({ repo: 'a/b', pr: 7 })).toBeNull()
    expect(readableInput({ count: 7 })).toBeNull()
    expect(readableInput(null)).toBeNull()
  })
})

describe('memberName', () => {
  it('reads the display name from the directory', () => {
    expect(memberName(networkSnapshot(true), 'peer')).toBe('Peer Person')
  })

  it('is null for unknown instances or without a directory', () => {
    expect(memberName(networkSnapshot(true), 'stranger')).toBeNull()
    expect(memberName(undefined, 'peer')).toBeNull()
    expect(memberName(networkSnapshot(true), '')).toBeNull()
  })
})

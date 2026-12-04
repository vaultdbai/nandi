import { describe, expect, it } from 'vitest'
import { formatPorts, parsePorts } from './agent-ports-model'

describe('parsePorts', () => {
  it('takes ports with commas or spaces', () => {
    expect(parsePorts('')).toEqual({ ports: [], error: null })
    expect(parsePorts(' 3000, 8080  5173 ')).toEqual({
      ports: [3000, 8080, 5173],
      error: null,
    })
    expect(parsePorts('1, 65535').error).toBeNull()
  })

  it('refuses what is not a port', () => {
    for (const text of ['0', '65536', 'abc', '30.5', '-1'])
      expect(parsePorts(text).error, text).toBe('agentPage.ports.errors.range')
  })

  it('refuses duplicates and more than five', () => {
    expect(parsePorts('3000, 3000').error).toBe(
      'agentPage.ports.errors.duplicate'
    )
    expect(parsePorts('1 2 3 4 5 6').error).toBe(
      'agentPage.ports.errors.tooMany'
    )
  })

  it('round-trips through formatPorts', () => {
    expect(parsePorts(formatPorts([3000, 8080])).ports).toEqual([3000, 8080])
  })
})

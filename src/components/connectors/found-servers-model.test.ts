import { describe, expect, it } from 'vitest'
import type { FoundServerInfo } from '@/lib/bindings'
import { foundToShow, originLabel } from './found-servers-model'

const server = (
  name: string,
  status: FoundServerInfo['status']
): FoundServerInfo => ({
  key: `claude-code/${name}`,
  name,
  origin: { kind: 'claudeCode' },
  file: '/home/me/.claude.json',
  transport: { type: 'stdio', command: 'npx', args: [] },
  envNames: [],
  headerNames: [],
  status,
  review: {
    id: name,
    name,
    description: '',
    command: 'npx',
    url: null,
    hosts: [],
    env: [],
    headers: [],
    oauth: false,
    tools: [],
    importKey: `claude-code/${name}`,
  },
})

describe('found-servers-model', () => {
  it('lists what needs review first and hides what was added', () => {
    const shown = foundToShow([
      server('zeta', { kind: 'needsThisComputer', reason: 'node' }),
      server('beta', { kind: 'needsReview' }),
      server('added', { kind: 'added', id: 'added' }),
      server('alpha', { kind: 'needsReview' }),
    ])
    expect(shown.map(s => s.name)).toEqual(['alpha', 'beta', 'zeta'])
    // Added since the list was read
    const fresh = foundToShow(
      [server('beta', { kind: 'needsReview' })],
      ['claude-code/beta']
    )
    expect(fresh).toEqual([])
  })

  it('names each settings file', () => {
    expect(originLabel({ kind: 'claudeCode' })).toBe(
      'foundServers.fromClaudeCode'
    )
    expect(originLabel({ kind: 'claudeCodeProject', folder: '/w' })).toBe(
      'foundServers.fromProject'
    )
    expect(originLabel({ kind: 'mcpJson', folder: '/w' })).toBe(
      'foundServers.fromMcpJson'
    )
    expect(originLabel({ kind: 'claudeDesktop' })).toBe(
      'foundServers.fromDesktop'
    )
  })
})

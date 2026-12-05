import { describe, expect, it } from 'vitest'
import type { McpServerCheck, McpServerInput } from '@/lib/bindings'
import {
  canAdd,
  confirmedTools,
  EMPTY_SERVER_FORM,
  formFrom,
  formProblem,
  serverInput,
  splitList,
  suggestedChoices,
} from './add-server-model'

const CHECK: McpServerCheck = {
  id: 'tracker',
  runs: 'npx -y @acme/mcp@1.4.2',
  pinnedFrom: 'latest',
  needsThisComputer: null,
  needsSignIn: false,
  error: null,
  tools: [
    { name: 'list_issues', description: 'List', readOnlyHint: true },
    { name: 'delete_issue', description: 'Delete', readOnlyHint: false },
  ],
  hosts: ['api.acme.example'],
}

describe('add-server-model', () => {
  it('pre-ticks only the tools the server says only read', () => {
    const choices = suggestedChoices(CHECK.tools)
    expect(choices).toEqual({ list_issues: true, delete_issue: false })
    expect(confirmedTools(CHECK.tools, choices)).toEqual([
      { name: 'list_issues', description: 'List', access: 'read' },
      { name: 'delete_issue', description: 'Delete', access: 'write' },
    ])
    // The person unticks it: it asks on every call
    const unticked = confirmedTools(CHECK.tools, { list_issues: false })
    expect(unticked.every(tool => tool.access === 'write')).toBe(true)
  })

  it('builds the input for a command with env values', () => {
    const input = serverInput(
      {
        ...EMPTY_SERVER_FORM,
        name: ' Tracker ',
        server: 'command',
        command: 'npx -y @acme/mcp',
        hosts: 'api.acme.example, other.example\n',
        env: [
          { name: 'ACME_KEY', value: 'sk-1', imported: false },
          { name: ' ', value: 'dropped', imported: false },
        ],
        headers: [{ name: 'X', value: 'y', imported: false }],
        oauth: true,
      },
      CHECK,
      { list_issues: true }
    )
    expect(input.name).toBe('Tracker')
    expect(input.url).toBeNull()
    expect(input.hosts).toEqual(['api.acme.example', 'other.example'])
    expect(input.env).toEqual([{ name: 'ACME_KEY', value: 'sk-1' }])
    expect(input.headers).toEqual([])
    expect(input.oauth).toBe(false)
    expect(input.id).toBe('tracker')
  })

  it('keeps imported values out of the form', () => {
    const review: McpServerInput = {
      id: 'tracker',
      name: 'tracker',
      description: '',
      command: 'npx -y @acme/mcp@1.2.0',
      url: null,
      hosts: [],
      env: [{ name: 'ACME_KEY', value: null }],
      headers: [],
      oauth: false,
      tools: [],
      importKey: 'claude-code/tracker',
    }
    const form = formFrom(review)
    expect(form.server).toBe('command')
    expect(form.env).toEqual([{ name: 'ACME_KEY', value: '', imported: true }])
    // Untouched: Rust reads it from the file at review
    expect(serverInput(form, null, {}).env).toEqual([
      { name: 'ACME_KEY', value: null },
    ])
    expect(serverInput(form, null, {}).importKey).toBe('claude-code/tracker')
  })

  it('says what is missing and when Add is allowed', () => {
    expect(formProblem(EMPTY_SERVER_FORM)).toBe('addServer.needName')
    expect(formProblem({ ...EMPTY_SERVER_FORM, name: 'x' })).toBe(
      'addServer.needUrl'
    )
    expect(
      formProblem({ ...EMPTY_SERVER_FORM, name: 'x', server: 'command' })
    ).toBe('addServer.needCommand')
    expect(canAdd(null)).toBe(false)
    expect(canAdd(CHECK)).toBe(true)
    expect(
      canAdd({ ...CHECK, needsThisComputer: 'node on this computer' })
    ).toBe(false)
    expect(splitList(' a ,b\nc ')).toEqual(['a', 'b', 'c'])
  })
})

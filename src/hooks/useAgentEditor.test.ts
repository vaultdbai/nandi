import { describe, expect, it } from 'vitest'
import {
  isValidHost,
  parseAgentDefinition,
  rebaseDraft,
  toDefinitionInput,
  validateDraft,
  type EditorDraft,
} from './useAgentEditor'

const draft = (patch: Partial<EditorDraft> = {}): EditorDraft => ({
  name: 'Writer',
  description: '',
  agentBody: '',
  instructions: '',
  modelProvider: '',
  modelName: '',
  image: '',
  baseImage: '',
  ports: '',
  env: [],
  memoryMb: '',
  cpu: '',
  tools: [],
  network: [],
  pilots: [],
  runtime: 'native',
  runtimeModel: '',
  awsProfile: '',
  awsMode: 'proxy',
  awsRole: '',
  awsSessionMinutes: '',
  awsRegions: '',
  awsAllowChanges: false,
  ...patch,
})

describe('validateDraft', () => {
  it('accepts a minimal draft', () => {
    expect(validateDraft(draft())).toEqual({})
  })

  it('requires a name', () => {
    expect(validateDraft(draft({ name: '  ' })).name).toBe(
      'editor.errors.nameRequired'
    )
    expect(validateDraft(draft({ name: 'x'.repeat(201) })).name).toBe(
      'editor.errors.tooLong'
    )
  })

  it('needs a provider and a model name together', () => {
    expect(validateDraft(draft({ modelProvider: 'claude' })).model).toBe(
      'editor.errors.modelNameRequired'
    )
    expect(validateDraft(draft({ modelName: 'x' })).model).toBe(
      'editor.errors.modelProvider'
    )
    expect(
      validateDraft(draft({ modelProvider: 'gemini', modelName: 'pro' })).model
    ).toBe('editor.errors.modelProvider')
    expect(
      validateDraft(draft({ modelProvider: 'claude', modelName: 'a b' })).model
    ).toBe('editor.errors.noSpaces')
    expect(
      validateDraft(
        draft({ modelProvider: 'claude', modelName: 'claude-sonnet-5' })
      )
    ).toEqual({})
  })

  it('checks container limits', () => {
    expect(validateDraft(draft({ memoryMb: '8' })).memoryMb).toBeDefined()
    expect(validateDraft(draft({ memoryMb: '1.5' })).memoryMb).toBeDefined()
    expect(validateDraft(draft({ memoryMb: '2048' })).memoryMb).toBeUndefined()
    expect(validateDraft(draft({ cpu: '0' })).cpu).toBeDefined()
    expect(validateDraft(draft({ cpu: '300' })).cpu).toBeDefined()
    expect(validateDraft(draft({ cpu: 'abc' })).cpu).toBeDefined()
    expect(validateDraft(draft({ cpu: '1.5' })).cpu).toBeUndefined()
    expect(validateDraft(draft({ image: 'a b' })).image).toBeDefined()
  })

  it('checks hosts and duplicate pilots', () => {
    expect(
      validateDraft(draft({ network: ['api.github.com', 'a.*.com'] })).network
    ).toBe('editor.errors.invalidHost')
    expect(validateDraft(draft({ pilots: ['b', 'b'] })).pilots).toBe(
      'editor.errors.duplicatePilot'
    )
  })
})

describe('environment variables', () => {
  const rows = (...pairs: [string, string][]) =>
    pairs.map(([name, value]) => ({ name, value }))

  it('are saved as a map, with blank rows dropped', () => {
    const input = toDefinitionInput(
      draft({ env: rows(['DEVELOPMENT', 'true'], ['', ''], [' LOG ', 'x']) })
    )
    expect(input.env).toEqual({ DEVELOPMENT: 'true', LOG: 'x' })
    expect(
      validateDraft(draft({ env: rows(['DEVELOPMENT', 'true']) }))
    ).toEqual({})
  })

  it('report the first row error', () => {
    expect(validateDraft(draft({ env: rows(['lower', 'x']) })).env).toBe(
      'agentPage.env.errors.name'
    )
  })

  it('load as sorted rows', () => {
    const definition = parseAgentDefinition({
      id: 'a',
      name: 'A',
      env: { ZED: '1', DEVELOPMENT: 'true' },
    })
    expect(definition.draft.env).toEqual(
      rows(['DEVELOPMENT', 'true'], ['ZED', '1'])
    )
    expect(parseAgentDefinition({ id: 'a', name: 'A' }).draft.env).toEqual([])
  })
})

describe('isValidHost', () => {
  it('matches the backend rules', () => {
    for (const host of [
      'api.example.com',
      '*.example.com',
      '*',
      'x.io:8443',
      // A pasted address is reduced to its host and port
      'https://foo.google.com:8443/path?q=1',
      'https://*.google.com/',
    ])
      expect(isValidHost(host), host).toBe(true)
    for (const host of [
      '',
      'a.*.com',
      '*x.com',
      '**.x.com',
      'host:99999',
      'a b',
    ])
      expect(isValidHost(host), host).toBe(false)
  })
})

describe('toDefinitionInput', () => {
  it('trims and converts the draft', () => {
    const input = toDefinitionInput(
      draft({
        name: ' Writer ',
        modelProvider: 'claude',
        modelName: 'claude-sonnet-5',
        memoryMb: '2048',
        cpu: '1.5',
        tools: ['shell', ' '],
      })
    )
    expect(input).toMatchObject({
      name: 'Writer',
      modelProvider: 'claude',
      image: null,
      memoryMb: 2048,
      cpu: 1.5,
      capabilities: { tools: ['shell'], network: [], pilots: [] },
    })
  })
})

describe('parseAgentDefinition', () => {
  it('reads what repoLoadEntity returns', () => {
    const definition = parseAgentDefinition({
      id: 'writer',
      name: 'Writer',
      agentBody: 'Write.',
      memoryMb: 2048,
      cpu: null,
      capabilities: { tools: ['shell'], network: ['a.io'], pilots: [] },
      readOnly: false,
      allowedTools: null,
      requiresApproval: ['shell', 'write_file'],
      networkRules: [{ host: 'a.io', methods: ['GET'] }],
      agentMd: '---\nname: Writer\n---\n',
    })
    expect(definition.draft).toMatchObject({
      name: 'Writer',
      agentBody: 'Write.',
      memoryMb: '2048',
      cpu: '',
      tools: ['shell'],
    })
    expect(definition.allowedTools).toBeNull()
    expect(definition.networkRules[0]?.methods).toEqual(['GET'])
    expect(() => parseAgentDefinition('nope')).toThrow()
  })
})

describe('runtime', () => {
  it('a harness runtime is saved with its model', () => {
    const harness = draft({ runtime: 'claude-code', runtimeModel: ' sonnet ' })
    const input = toDefinitionInput(harness)
    expect(input.runtime).toBe('claude-code')
    expect(input.runtimeModel).toBe('sonnet')
  })

  it('native saves no runtime model', () => {
    const native = draft({ runtime: 'native', runtimeModel: 'sonnet' })
    expect(toDefinitionInput(native).runtimeModel).toBeNull()
  })

  it('reads the runtime from a loaded definition, native by default', () => {
    expect(parseAgentDefinition({ id: 'a', name: 'A' }).draft.runtime).toBe(
      'native'
    )
    const loaded = parseAgentDefinition({
      id: 'a',
      name: 'A',
      runtime: 'gemini-cli',
      runtimeModel: 'gemini-2.5-pro',
    })
    expect(loaded.draft.runtime).toBe('gemini-cli')
    expect(loaded.draft.runtimeModel).toBe('gemini-2.5-pro')
  })
})

describe('AWS profile', () => {
  it('is read from the definition and saved trimmed, empty as the default', () => {
    const loaded = parseAgentDefinition({
      id: 'ops',
      name: 'Ops',
      awsProfile: 'work',
      hasAws: true,
    })
    expect(loaded.draft.awsProfile).toBe('work')
    expect(loaded.hasAws).toBe(true)
    expect(parseAgentDefinition({ id: 'a', name: 'A' }).hasAws).toBe(false)

    expect(toDefinitionInput(draft({ awsProfile: ' work ' })).awsProfile).toBe(
      'work'
    )
    expect(toDefinitionInput(draft({ awsProfile: ' ' })).awsProfile).toBeNull()
  })
})

describe('AWS keys settings', () => {
  const role = 'arn:aws:iam::123456789012:role/nandi-agents'

  it('are read from the definition', () => {
    const loaded = parseAgentDefinition({
      id: 'ops',
      name: 'Ops',
      awsMode: 'keys',
      awsRole: role,
      awsSessionMinutes: 45,
      awsRegions: ['us-east-1', 'eu-west-1'],
      awsAllowChanges: true,
    })
    expect(loaded.draft).toMatchObject({
      awsMode: 'keys',
      awsRole: role,
      awsSessionMinutes: '45',
      awsRegions: 'us-east-1, eu-west-1',
      awsAllowChanges: true,
    })
    expect(parseAgentDefinition({ id: 'a', name: 'A' }).draft.awsMode).toBe(
      'proxy'
    )
  })

  it('are saved trimmed, and the keys-only ones only in keys mode', () => {
    const keys = toDefinitionInput(
      draft({
        awsMode: 'keys',
        awsRole: ` ${role} `,
        awsSessionMinutes: ' 45 ',
        awsRegions: 'US-East-1 eu-west-1',
        awsAllowChanges: true,
      })
    )
    expect(keys).toMatchObject({
      awsMode: 'keys',
      awsRole: role,
      awsSessionMinutes: 45,
      awsRegions: ['us-east-1', 'eu-west-1'],
      awsAllowChanges: true,
    })
    const proxy = toDefinitionInput(
      draft({ awsSessionMinutes: '45', awsAllowChanges: true })
    )
    expect(proxy).toMatchObject({
      awsMode: 'proxy',
      awsRole: null,
      awsSessionMinutes: null,
      awsRegions: [],
      awsAllowChanges: false,
    })
  })

  it('are checked before saving', () => {
    expect(validateDraft(draft({ awsRole: 'nope' })).awsRole).toBe(
      'editor.errors.awsRole'
    )
    expect(validateDraft(draft({ awsRegions: 'mars' })).awsRegions).toBe(
      'editor.errors.awsRegions'
    )
    const keys = draft({ awsMode: 'keys', awsSessionMinutes: '90' })
    expect(validateDraft(keys).awsMinutes).toBe('editor.errors.awsMinutes')
    // Minutes only count in keys mode
    expect(
      validateDraft(draft({ awsSessionMinutes: '90' })).awsMinutes
    ).toBeUndefined()
    expect(validateDraft(draft({ awsMode: 'keys', awsRole: role }))).toEqual({})
  })
})

describe('rebaseDraft', () => {
  it('keeps an unsaved image when the saved definition changes under it', () => {
    const before = draft()
    // The person picked an image; a mount was saved on its own meanwhile
    const typed = draft({ image: 'nandi-a:1', baseImage: 'myorg/tools:1' })
    const after = draft({ description: 'Now with a folder' })
    const next = rebaseDraft(typed, before, after)
    expect(next.image).toBe('nandi-a:1')
    expect(next.baseImage).toBe('myorg/tools:1')
    // What they hadn't touched follows the saved definition
    expect(next.description).toBe('Now with a folder')
  })

  it('is unchanged when nothing was saved under it', () => {
    const typed = draft({ name: 'Other' })
    expect(rebaseDraft(typed, draft(), draft())).toEqual(typed)
  })
})

import { describe, expect, it } from 'vitest'
import type { LocalImage } from '@/lib/bindings'
import {
  choiceFromFields,
  choiceIncomplete,
  fieldsFromChoice,
  imageSize,
  referenceError,
  registryOf,
} from './agent-image-model'

const local: LocalImage[] = [
  {
    reference: 'corp/ml:3.11',
    sizeBytes: 900_000_000,
    created: 2,
    nandiReady: false,
  },
  {
    reference: 'ghcr.io/acme/agent:1',
    sizeBytes: 400_000_000,
    created: 1,
    nandiReady: true,
  },
]

describe('choiceFromFields', () => {
  it('is the default with neither key', () => {
    expect(choiceFromFields({ image: '', baseImage: ' ' }, local)).toEqual({
      kind: 'default',
      reference: '',
    })
  })

  it('is a local image when the reference is on this machine', () => {
    expect(
      choiceFromFields({ image: '', baseImage: 'corp/ml:3.11' }, local)
    ).toEqual({ kind: 'local', reference: 'corp/ml:3.11' })
    expect(
      choiceFromFields({ image: 'ghcr.io/acme/agent:1', baseImage: '' }, local)
    ).toEqual({ kind: 'local', reference: 'ghcr.io/acme/agent:1' })
  })

  it('is their own image when it is not here yet', () => {
    expect(
      choiceFromFields({ image: '', baseImage: 'registry.corp/x:1' }, [])
    ).toEqual({ kind: 'own', reference: 'registry.corp/x:1' })
  })
})

describe('fieldsFromChoice', () => {
  it('saves nothing for the default', () => {
    expect(
      fieldsFromChoice({ kind: 'default', reference: 'corp/ml:3.11' }, local)
    ).toEqual({ image: '', baseImage: '' })
  })

  it('saves a ready local image as image, to run as it is', () => {
    expect(
      fieldsFromChoice(
        { kind: 'local', reference: 'ghcr.io/acme/agent:1' },
        local
      )
    ).toEqual({ image: 'ghcr.io/acme/agent:1', baseImage: '' })
  })

  it('saves any other image as the base for Nandi to layer', () => {
    expect(
      fieldsFromChoice({ kind: 'local', reference: 'corp/ml:3.11' }, local)
    ).toEqual({ image: '', baseImage: 'corp/ml:3.11' })
    // Typed by the person: always the base, even when it is ready
    expect(
      fieldsFromChoice(
        { kind: 'own', reference: ' ghcr.io/acme/agent:1 ' },
        local
      )
    ).toEqual({ image: '', baseImage: 'ghcr.io/acme/agent:1' })
  })

  it('round-trips through choiceFromFields', () => {
    for (const reference of ['corp/ml:3.11', 'ghcr.io/acme/agent:1']) {
      const fields = fieldsFromChoice({ kind: 'local', reference }, local)
      expect(choiceFromFields(fields, local)).toEqual({
        kind: 'local',
        reference,
      })
    }
  })
})

describe('choiceIncomplete', () => {
  const none = { image: '', baseImage: '' }
  const picked = fieldsFromChoice(
    { kind: 'local', reference: 'corp/ml:3.11' },
    local
  )
  const own = { image: '', baseImage: 'registry.example.com/a:1' }

  it('never waits on the default', () => {
    expect(choiceIncomplete('default', '', none, local)).toBe(false)
  })

  it('waits until a local image is picked', () => {
    expect(choiceIncomplete('local', '', none, local)).toBe(true)
    expect(choiceIncomplete('local', '', own, local)).toBe(true)
    expect(choiceIncomplete('local', '', picked, local)).toBe(false)
  })

  it('waits until a typed image is confirmed with Use this image', () => {
    expect(choiceIncomplete('own', '', none, local)).toBe(true)
    expect(choiceIncomplete('own', 'corp/other:1', none, local)).toBe(true)
    // A local image picked before switching is not "your own image"
    expect(choiceIncomplete('own', '', picked, local)).toBe(true)
    expect(
      choiceIncomplete('own', 'registry.example.com/a:2', own, local)
    ).toBe(true)
    expect(
      choiceIncomplete('own', ' registry.example.com/a:1 ', own, local)
    ).toBe(false)
  })
})

describe('referenceError', () => {
  it('takes the references Docker takes', () => {
    for (const good of [
      'python:3.12-slim',
      'ubuntu',
      'ghcr.io/acme/tools:1.4',
      'localhost:5000/tools',
      'Registry.Corp:5000/team/ml:V2',
      `python@sha256:${'a'.repeat(64)}`,
    ])
      expect(referenceError(good), good).toBeNull()
  })

  it('names what is wrong', () => {
    expect(referenceError('')).toBe('agentPage.image.errors.required')
    expect(referenceError('a b')).toBe('agentPage.image.errors.spaces')
    expect(referenceError('--privileged')).toBe('agentPage.image.errors.format')
    expect(referenceError('python:')).toBe('agentPage.image.errors.format')
    expect(referenceError('tools;rm')).toBe('agentPage.image.errors.characters')
    expect(referenceError('python@sha256:abc')).toBe(
      'agentPage.image.errors.digest'
    )
    expect(referenceError('Acme/Tools:1')).toBe(
      'agentPage.image.errors.lowercase'
    )
    expect(referenceError('a'.repeat(256))).toBe(
      'agentPage.image.errors.tooLong'
    )
  })
})

describe('registryOf', () => {
  it('is Docker Hub without a host', () => {
    expect(registryOf('python:3.12-slim')).toBe('docker.io')
    expect(registryOf('library/python')).toBe('docker.io')
  })

  it('is the host when there is one', () => {
    expect(registryOf('ghcr.io/acme/tools:1')).toBe('ghcr.io')
    expect(registryOf('registry.corp:5000/team/ml')).toBe('registry.corp')
    expect(registryOf('localhost:5000/tools')).toBe('localhost')
  })
})

describe('imageSize', () => {
  it('rounds to megabytes', () => {
    expect(imageSize(900_000_000)).toBe('900 MB')
    expect(imageSize(10)).toBe('1 MB')
  })
})

import { describe, expect, it } from 'vitest'
import type { EntryView, HostRegistriesFound } from '@/lib/bindings'
import {
  canTest,
  changed,
  draftFrom,
  anyRegistrySet,
  detectedUrl,
  entryChoices,
  fillFromDetected,
  hasDetected,
  isDockerHost,
  isHttpsUrl,
  problems,
  registriesFrom,
  REGISTRIES_AGENT,
} from './package-registries-model'

const empty = draftFrom({})

describe('package registries form', () => {
  it('takes https on the default port only', () => {
    expect(isHttpsUrl('https://artifactory.example.com/api/npm/npm/')).toBe(
      true
    )
    for (const url of [
      'http://artifactory.example.com/simple',
      'https://artifactory.example.com:8443/simple',
      'https://user:pw@artifactory.example.com/simple',
      'https://artifactory.example.com/simple?token=x',
      'https://10.0.0.5/simple',
      'artifactory.example.com',
    ]) {
      expect(isHttpsUrl(url), url).toBe(false)
    }
  })

  it('takes a Docker host the way docker login names it', () => {
    for (const host of [
      'registry.example.com',
      'registry.example.com:5000/team',
    ]) {
      expect(isDockerHost(host), host).toBe(true)
    }
    for (const host of ['https://registry.example.com', 'a b', '', 'x:0']) {
      expect(isDockerHost(host), host).toBe(false)
    }
  })

  it('saves blank fields as not set and refuses half a registry', () => {
    expect(registriesFrom(empty)).toEqual({
      docker: null,
      pip: null,
      npm: null,
      ca_file: null,
    })
    const pip = {
      ...empty,
      pipUrl: ' https://reg.example.com/simple ',
      pipEntry: 'artifactory',
    }
    expect(registriesFrom(pip)?.pip).toEqual({
      url: 'https://reg.example.com/simple',
      entry: 'artifactory',
    })
    expect(problems({ ...pip, pipEntry: '' }).pip).toBe(
      'registries.problem.needsEntry'
    )
    expect(problems({ ...empty, npmEntry: 'artifactory' }).npm).toBe(
      'registries.problem.needsUrl'
    )
    expect(registriesFrom({ ...pip, pipEntry: '' })).toBeNull()
    expect(changed(pip, {})).toBe(true)
    expect(changed(empty, {})).toBe(false)
  })

  it('keeps the company CA file through a save', () => {
    const saved = { ca_file: '/etc/ssl/company-ca.pem' }
    const draft = draftFrom(saved)
    expect(draft.caFile).toBe('/etc/ssl/company-ca.pem')
    expect(registriesFrom(draft)?.ca_file).toBe('/etc/ssl/company-ca.pem')
    expect(changed(draft, saved)).toBe(false)
    expect(changed({ ...draft, caFile: ' ' }, saved)).toBe(true)
    expect(registriesFrom({ ...draft, caFile: ' ' })?.ca_file).toBeNull()
  })

  it('offers keys and tokens, those allowed for registries first', () => {
    const entry = (
      name: string | null,
      kind: EntryView['kind'],
      agents: string[],
      auth = 'header'
    ) =>
      ({
        name,
        kind,
        rules: { kind, hosts: [], agents, auth },
      }) as unknown as EntryView
    const choices = entryChoices([
      entry('zeta', 'token', [REGISTRIES_AGENT]),
      entry('alpha', 'apiKey', ['writer']),
      entry('login', 'login', [REGISTRIES_AGENT]),
      entry('basic', 'login', [REGISTRIES_AGENT], 'basic'),
      entry(null, 'token', [REGISTRIES_AGENT]),
    ])
    expect(choices).toEqual([
      { name: 'basic', forRegistries: true },
      { name: 'zeta', forRegistries: true },
      { name: 'alpha', forRegistries: false },
    ])
  })
})

describe('the Test button', () => {
  const saved = {
    docker: 'registry.example.com',
    pip: { url: 'https://art.example.com/simple', entry: 'art' },
  }

  it('is on for a saved registry, off for one that is not set', () => {
    const draft = draftFrom(saved)
    expect(canTest('docker', draft, saved)).toBe(true)
    expect(canTest('pip', draft, saved)).toBe(true)
    expect(canTest('npm', draft, saved)).toBe(false)
  })

  it('is off while that registry is edited, since the test reads what is saved', () => {
    const draft = { ...draftFrom(saved), pipUrl: 'https://other.example.com/s' }
    expect(canTest('pip', draft, saved)).toBe(false)
    expect(canTest('docker', draft, saved)).toBe(true)
    expect(
      canTest('pip', { ...draftFrom(saved), pipEntry: 'another' }, saved)
    ).toBe(false)
  })

  it('is off for a registry only typed into the form', () => {
    const draft = { ...draftFrom({}), npmUrl: 'https://art.example.com/npm/' }
    expect(canTest('npm', draft, {})).toBe(false)
  })
})

describe('fill from this computer', () => {
  const found = (
    registries: HostRegistriesFound['registries'],
    dockerHosts: string[] = []
  ): HostRegistriesFound => ({
    registries,
    dockerHosts,
    npmScopes: [],
    notes: [],
    companyCa: null,
  })
  const npm = {
    kind: 'npm',
    url: 'https://art.example.com/api/npm/npm/',
    source: '~/.npmrc',
    credential: 'none' as const,
    credentialSource: null,
    inEffect: true,
  }
  const detected = found([npm], ['docker.art.example.com'])

  it('fills empty fields and leaves the Lock box entries alone', () => {
    const filled = fillFromDetected(empty, detected)
    expect(filled.docker).toBe('docker.art.example.com')
    expect(filled.npmUrl).toBe('https://art.example.com/api/npm/npm/')
    expect(filled.pipUrl).toBe('')
    expect(filled.npmEntry).toBe('')
  })

  it('never overwrites what is set', () => {
    const set = {
      ...empty,
      docker: 'mine.example.com',
      npmUrl: 'https://x.io/',
    }
    const filled = fillFromDetected(set, detected)
    expect(filled.docker).toBe('mine.example.com')
    expect(filled.npmUrl).toBe('https://x.io/')
  })

  it('drops the public defaults and any user info', () => {
    const publicNpm = { ...npm, url: 'https://registry.npmjs.org/' }
    expect(detectedUrl(found([publicNpm]), 'npm')).toBeNull()
    const withUser = { ...npm, url: 'https://bob:pw@art.example.com/npm/?t=1' }
    expect(detectedUrl(found([withUser]), 'npm')?.url).toBe(
      'https://art.example.com/npm/'
    )
  })

  it('knows whether anything was found or set', () => {
    expect(hasDetected(detected)).toBe(true)
    expect(hasDetected(found([]))).toBe(false)
    expect(anyRegistrySet({})).toBe(false)
    expect(anyRegistrySet({ docker: 'registry.example.com' })).toBe(true)
  })
})

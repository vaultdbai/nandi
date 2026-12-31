import { describe, expect, it } from 'vitest'
import type { EgressLogEntry } from '@/lib/tauri-bindings'
import {
  accessMode,
  blockedSite,
  localPortOf,
  withSite,
} from './network-access-model'

const entry = (patch: Partial<EgressLogEntry>): EgressLogEntry => ({
  ts: 0,
  agentId: 'writer',
  kind: 'fetch',
  target: 'GET https://api.example.com/v1',
  allowed: false,
  status: null,
  durationMs: null,
  error: null,
  ...patch,
})

describe('accessMode', () => {
  it('reads none, some, or any site', () => {
    expect(accessMode([])).toBe('none')
    expect(accessMode([' '])).toBe('none')
    expect(accessMode(['api.example.com'])).toBe('some')
    expect(accessMode(['api.example.com', '*'])).toBe('any')
  })
})

describe('withSite', () => {
  it('adds a new site, normalized', () => {
    expect(withSite(['a.com'], ' API.Example.com. ')).toEqual([
      'a.com',
      'api.example.com',
    ])
  })

  it('reduces a pasted address to its host, keeping the port', () => {
    expect(withSite([], 'https://Foo.Google.com:8443/path?q=1')).toEqual([
      'foo.google.com:8443',
    ])
    expect(withSite([], 'https://*.google.com/')).toEqual(['*.google.com'])
  })

  it('leaves the list alone when the site is there or every site is', () => {
    const sites = ['Api.Example.com']
    expect(withSite(sites, 'api.example.com')).toBe(sites)
    const any = ['*']
    expect(withSite(any, 'b.com')).toBe(any)
    expect(withSite(sites, ' ')).toBe(sites)
  })
})

describe('blockedSite', () => {
  it('takes the host of a blocked fetch, with a non-default port', () => {
    expect(blockedSite(entry({}))).toBe('api.example.com')
    expect(
      blockedSite(entry({ target: 'POST http://localhost:8080/hook' }))
    ).toBe('localhost:8080')
  })

  it('takes the host of a blocked tunnel, dropping port 443', () => {
    expect(blockedSite(entry({ kind: 'tunnel', target: 'Pypi.org:443' }))).toBe(
      'pypi.org'
    )
    expect(
      blockedSite(entry({ kind: 'tunnel', target: 'git.example.com:22' }))
    ).toBe('git.example.com:22')
  })

  it('has nothing to allow for allowed requests, AWS, or bad targets', () => {
    expect(blockedSite(entry({ allowed: true }))).toBeNull()
    expect(
      blockedSite(entry({ kind: 'aws', target: 's3:GetObject arn:aws:s3:::b' }))
    ).toBeNull()
    expect(blockedSite(entry({ target: 'GET not a url' }))).toBeNull()
  })
})

describe('localPortOf', () => {
  it('reads only the rule that allows one port on this computer', () => {
    expect(localPortOf('127.0.0.1:3000')).toBe(3000)
    expect(localPortOf(' http://127.0.0.1:8080/ ')).toBe(8080)
    for (const other of [
      '127.0.0.1',
      'localhost:3000',
      '*',
      'a.example.com:3000',
    ]) {
      expect(localPortOf(other)).toBeNull()
    }
  })
})

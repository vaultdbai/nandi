import { describe, expect, it } from 'vitest'
import { hostAndPort, withoutPort } from './site-pattern'

describe('hostAndPort', () => {
  it('reduces a pasted address to its host and port', () => {
    for (const [pasted, host] of [
      ['https://foo.google.com:8443/path?q=1', 'foo.google.com:8443'],
      ['HTTP://user:pw@Foo.google.com/x#y', 'Foo.google.com'],
      ['https://*.google.com/', '*.google.com'],
      [' *.google.com ', '*.google.com'],
      ['foo.google.com/path', 'foo.google.com'],
      ['foo.google.com:8443', 'foo.google.com:8443'],
      ['user@foo.google.com', 'user@foo.google.com'],
    ] as const)
      expect(hostAndPort(pasted), pasted).toBe(host)
  })
})

describe('withoutPort', () => {
  it('drops a numeric port only', () => {
    expect(withoutPort('foo.google.com:8443')).toBe('foo.google.com')
    expect(withoutPort('foo.google.com')).toBe('foo.google.com')
    expect(withoutPort('foo.google.com:')).toBe('foo.google.com:')
    expect(withoutPort('a:b')).toBe('a:b')
  })
})

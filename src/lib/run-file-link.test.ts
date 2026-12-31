import { describe, expect, it } from 'vitest'
import { isPageFile, parseRunFileLink } from './run-file-link'

describe('parseRunFileLink', () => {
  it('reads the run and the file', () => {
    expect(parseRunFileLink('nandi://run/0b9c-2f1e/files/report.html')).toEqual(
      { runId: '0b9c-2f1e', name: 'report.html' }
    )
    expect(parseRunFileLink('nandi://run/r1/files/data/a%20b.csv')).toEqual({
      runId: 'r1',
      name: 'data/a b.csv',
    })
  })

  it('refuses anything that could leave the run folder or is another link', () => {
    for (const href of [
      'nandi://run/r1/files/../x',
      'nandi://run/r1/files/%2e%2e/x',
      'nandi://run/r1/files//x',
      'nandi://run/r1/files/a%5Cb',
      'nandi://run/../files/x',
      'nandi://run/r1/files/',
      'nandi://request/abc',
      'https://example.com/run/r1/files/x',
    ]) {
      expect(parseRunFileLink(href), href).toBeNull()
    }
  })

  it('knows pages and SVGs', () => {
    expect(isPageFile('a.HTML')).toBe(true)
    expect(isPageFile('b.svg')).toBe(true)
    expect(isPageFile('c.png')).toBe(false)
  })
})

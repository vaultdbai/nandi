import { describe, expect, it } from 'vitest'
import { plainHost, TRACKER_ISSUES, trackerIssueUrl } from './tracker-report'

describe('trackerIssueUrl', () => {
  it('fills in only the host and the version', () => {
    const url = new URL(
      trackerIssueUrl('tracker', 'Ads.Example.com.', '0.3.4') ?? ''
    )
    expect(`${url.origin}${url.pathname}`).toBe(TRACKER_ISSUES)
    expect(Object.fromEntries(url.searchParams)).toEqual({
      template: 'tracker.yml',
      title: 'Tracker: ads.example.com',
      report: 'Add it to the list',
      host: 'ads.example.com',
      version: '0.3.4',
    })
  })

  it('says which way the report goes', () => {
    const url = new URL(
      trackerIssueUrl('notTracker', 'cdn.example.org', '0.3.4') ?? ''
    )
    expect(url.searchParams.get('title')).toBe('Not a tracker: cdn.example.org')
    expect(url.searchParams.get('report')).toBe('Take it off the list')
  })

  it('refuses anything that is not a plain host name', () => {
    for (const bad of [
      '',
      'localhost',
      '127.0.0.1',
      '[::1]',
      'a b.com',
      'evil.com/path?x=1',
      'evil.com&title=x',
      '-a.com',
      'a_b.com',
      'https://evil.com',
      `${'a'.repeat(64)}.com`,
    ]) {
      expect(trackerIssueUrl('tracker', bad, '0.3.4'), bad).toBeNull()
    }
  })

  it('reads hosts the way the list does', () => {
    expect(plainHost('AD.DoubleClick.NET.')).toBe('ad.doubleclick.net')
    expect(plainHost('example.123')).toBeNull()
  })
})

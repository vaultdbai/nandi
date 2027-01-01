import { describe, expect, it } from 'vitest'
import { DEFAULT_AGENT } from '@/lib/bindings'
import { approvalSummary } from '@/components/inbox/approval-model'
import {
  accessChoices,
  accessSentence,
  agentLabel,
  bareSite,
  answerMailboxes,
  canChooseMailboxes,
  decidedKey,
  parseAccessRequest,
  rawSiteHost,
  siteAnswers,
  type SiteAccess,
} from './access-model'

const ARGS = {
  agent: DEFAULT_AGENT,
  family: 'email',
  connectors: [{ id: 'outlook', name: 'Outlook' }],
  access: 'read',
  tool: 'email_search',
  details: ['Mail in your inbox', ''],
  askEveryTime: false,
}

describe('parseAccessRequest', () => {
  it('reads the args of a connector_access approval', () => {
    expect(parseAccessRequest(ARGS)).toEqual({
      agent: DEFAULT_AGENT,
      family: 'email',
      connectors: [{ id: 'outlook', name: 'Outlook' }],
      access: 'read',
      tool: 'email_search',
      details: ['Mail in your inbox'],
      askEveryTime: false,
      choice: null,
      decidedBy: null,
      site: null,
      mailboxes: [],
      grantedMailboxes: null,
    })
  })

  it('reads the mailboxes a request reaches and what its grant covers', () => {
    const parsed = parseAccessRequest({
      ...ARGS,
      mailboxes: ['me@work.com', '', 'me@home.com'],
      grantedMailboxes: ['me@work.com'],
    })
    expect(parsed?.mailboxes).toEqual(['me@work.com', 'me@home.com'])
    expect(parsed?.grantedMailboxes).toEqual(['me@work.com'])
  })

  it('lets the person choose mailboxes only when there are several', () => {
    const one = parseAccessRequest({ ...ARGS, mailboxes: ['me@work.com'] })
    expect(one && canChooseMailboxes(one)).toBe(false)
    expect(one && answerMailboxes(one, [])).toBeNull()
    const two = parseAccessRequest({
      ...ARGS,
      mailboxes: ['me@work.com', 'me@home.com'],
    })
    expect(two && canChooseMailboxes(two)).toBe(true)
    expect(two && answerMailboxes(two, [])).toEqual([
      'me@work.com',
      'me@home.com',
    ])
    expect(two && answerMailboxes(two, ['me@home.com'])).toEqual([
      'me@work.com',
    ])
    const calendar = parseAccessRequest({
      ...ARGS,
      family: 'calendar',
      mailboxes: ['a@x.com', 'b@y.com'],
    })
    expect(calendar && canChooseMailboxes(calendar)).toBe(false)
  })

  it('refuses args that are not an access request', () => {
    expect(parseAccessRequest(null)).toBeNull()
    expect(parseAccessRequest({ family: 'phone' })).toBeNull()
  })

  it('names a connector by its id when it has no name', () => {
    const parsed = parseAccessRequest({
      ...ARGS,
      connectors: [{ id: 'tracker' }, { name: 'no id' }],
    })
    expect(parsed?.connectors).toEqual([{ id: 'tracker', name: 'tracker' }])
  })

  it('keeps the choice and who decided', () => {
    const parsed = parseAccessRequest({
      ...ARGS,
      choice: 'allowSaved',
      decidedBy: 'Dev',
    })
    expect(parsed?.choice).toBe('allowSaved')
    expect(parsed?.decidedBy).toBe('Dev')
  })
})

describe('accessSentence', () => {
  it('says the family and access', () => {
    const request = parseAccessRequest(ARGS)
    if (!request) throw new Error('parse')
    expect(accessSentence(request, 'Nandi')).toEqual({
      key: 'emailRead',
      values: { agent: 'Nandi', names: 'Outlook' },
    })
    expect(
      accessSentence(
        { ...request, family: 'connector', access: 'write' },
        'Bot'
      ).key
    ).toBe('connectorWrite')
  })

  it('lists every account asked for', () => {
    const request = parseAccessRequest({
      ...ARGS,
      family: 'calendar',
      connectors: [
        { id: 'outlook-calendar', name: 'Outlook calendar' },
        { id: 'google-calendar', name: 'Google Calendar' },
      ],
    })
    if (!request) throw new Error('parse')
    expect(accessSentence(request, 'A').values.names).toBe(
      'Outlook calendar, Google Calendar'
    )
  })
})

describe('accessChoices', () => {
  it('offers every answer, or only once when a policy asks every time', () => {
    const request = parseAccessRequest(ARGS)
    if (!request) throw new Error('parse')
    expect(accessChoices(request)).toEqual([
      'allowOnce',
      'allowSaved',
      'allowLocal',
      'deny',
    ])
    expect(accessChoices({ ...request, askEveryTime: true })).toEqual([
      'allowOnce',
      'deny',
    ])
  })

  it('offers a shared folder once or always for that folder', () => {
    const request = parseAccessRequest({
      ...ARGS,
      family: 'folder',
      connectors: [{ id: 'folder__reports', name: 'reports' }],
      access: 'write',
      tool: 'write_file',
      details: ['/home/me/Reports/q4.md'],
    })
    if (!request) throw new Error('parse')
    expect(request.family).toBe('folder')
    expect(accessChoices(request)).toEqual(['allowOnce', 'allowSaved', 'deny'])
    expect(accessSentence(request, 'Writer')).toEqual({
      key: 'folderWrite',
      values: { agent: 'Writer', names: 'reports' },
    })
  })
})

describe('decidedKey', () => {
  it('prefers the recorded choice, else the status', () => {
    const request = parseAccessRequest(ARGS)
    if (!request) throw new Error('parse')
    expect(decidedKey({ ...request, choice: 'allowLocal' }, 'approved')).toBe(
      'allowLocal'
    )
    expect(decidedKey(request, 'approved')).toBe('allowed')
    expect(decidedKey(request, 'rejected')).toBe('deny')
    expect(decidedKey(request, 'expired')).toBe('expired')
  })
})

describe('approvalSummary for connector_access', () => {
  it('says who asks for what', () => {
    expect(approvalSummary('connector_access', ARGS)).toEqual({
      key: 'connectorAccess',
      values: { agent: 'Nandi', names: 'Outlook' },
    })
  })
})

describe('agentLabel', () => {
  it('turns an id into a name', () => {
    expect(agentLabel('pr-reviewer')).toBe('PR Reviewer')
  })
})

const SITE_ARGS = {
  agent: 'browser',
  family: 'site',
  connectors: [],
  access: 'read',
  tool: 'pilot_browser__browser_navigate',
  details: [],
  askEveryTime: false,
  site: {
    host: 'xn--bcher-kva.example',
    display: 'bücher.example',
    pilot: 'browser',
    reason: ' Find the hours ',
    canSave: true,
  },
}

describe('a site request', () => {
  it('reads the site, and refuses a site request without one', () => {
    expect(parseAccessRequest(SITE_ARGS)?.site).toEqual({
      host: 'xn--bcher-kva.example',
      display: 'bücher.example',
      pilot: 'browser',
      reason: 'Find the hours',
      canSave: true,
      subdomains: false,
      also: [],
      wildcard: null,
      wildcardDisplay: null,
      localPort: null,
    })
    expect(parseAccessRequest({ ...SITE_ARGS, site: null })).toBeNull()
    expect(parseAccessRequest({ ...SITE_ARGS, site: { host: '' } })).toBeNull()
  })

  it('names the site as people read it, and the raw host when it differs', () => {
    const request = parseAccessRequest(SITE_ARGS)
    if (!request?.site) throw new Error('parse')
    expect(accessSentence(request, 'Browser')).toEqual({
      key: 'site',
      values: { agent: 'Browser', names: 'bücher.example' },
    })
    expect(rawSiteHost(request.site)).toBe('xn--bcher-kva.example')
    expect(
      rawSiteHost({ ...request.site, display: request.site.host })
    ).toBeNull()
  })

  it('offers once or always, and always only when the agent can change', () => {
    const request = parseAccessRequest(SITE_ARGS)
    if (!request?.site) throw new Error('parse')
    expect(accessChoices(request)).toEqual(['allowOnce', 'allowSaved', 'deny'])
    expect(
      accessChoices({ ...request, site: { ...request.site, canSave: false } })
    ).toEqual(['allowOnce', 'deny'])
  })

  it('is summed up in the Inbox by the site', () => {
    expect(approvalSummary('connector_access', SITE_ARGS)).toEqual({
      key: 'siteAccess',
      values: { agent: 'Browser', site: 'bücher.example' },
    })
  })

  it('names every host a page needed in one card', () => {
    const grouped = {
      ...SITE_ARGS,
      site: {
        ...SITE_ARGS.site,
        host: 'www.gstatic.com',
        display: 'www.gstatic.com',
        also: ['encrypted-tbn0.gstatic.com', '', 7],
      },
    }
    const request = parseAccessRequest(grouped)
    if (!request?.site) throw new Error('parse')
    expect(request.site.also).toEqual(['encrypted-tbn0.gstatic.com'])
    expect(accessSentence(request, 'Nandi').values.names).toBe(
      'www.gstatic.com, encrypted-tbn0.gstatic.com'
    )
    expect(approvalSummary('connector_access', grouped).values).toEqual({
      agent: 'Browser',
      site: 'www.gstatic.com, encrypted-tbn0.gstatic.com',
    })
  })
})

describe('bareSite', () => {
  it('reads www.example.com as example.com', () => {
    expect(bareSite('www.youtube.com')).toBe('youtube.com')
    expect(bareSite('music.youtube.com')).toBe('music.youtube.com')
    expect(bareSite('youtube.com')).toBe('youtube.com')
    expect(bareSite('www.localhost')).toBe('www.localhost')
  })
})

describe('siteAnswers', () => {
  const site: SiteAccess = {
    host: 'shop.example.com',
    display: 'shop.example.com',
    pilot: 'web',
    reason: null,
    canSave: true,
    subdomains: false,
    also: [],
    wildcard: 'example.com',
    wildcardDisplay: 'example.com',
    localPort: null,
  }

  it('says one yes allows every host a page needs, and offers no wildcard', () => {
    const many = { ...site, also: ['cdn.plot.ly', 'fonts.example.net'] }
    expect(
      siteAnswers(many, true).map(a => [a.choice, a.subdomains, a.labelKey])
    ).toEqual([
      ['allowOnce', false, 'access.site.allowAllOnce'],
      ['allowSaved', false, 'access.site.allowAllAlways'],
    ])
    expect(siteAnswers(many, false)).toHaveLength(1)
  })

  it('offers the host and its domain, once and always, one click each', () => {
    expect(
      siteAnswers(site, true).map(a => [a.choice, a.subdomains, a.labelKey])
    ).toEqual([
      ['allowOnce', false, 'access.site.allowHostOnce'],
      ['allowOnce', true, 'access.site.allowWildcardOnce'],
      ['allowSaved', false, 'access.site.allowHostAlways'],
      ['allowSaved', true, 'access.site.allowWildcardAlways'],
    ])
  })

  it('leaves out always for an agent whose file cannot change', () => {
    expect(siteAnswers(site, false).map(a => a.choice)).toEqual([
      'allowOnce',
      'allowOnce',
    ])
  })

  it('leaves out the wildcard when the core offered none', () => {
    const answers = siteAnswers({ ...site, wildcard: null }, true)
    expect(answers.every(a => !a.subdomains)).toBe(true)
    expect(answers).toHaveLength(2)
  })

  it('reads the wildcard from the request', () => {
    const parsed = parseAccessRequest({
      agent: 'a',
      family: 'site',
      site: { host: 'shop.example.com', wildcard: 'example.com' },
    })
    expect(parsed?.site?.wildcard).toBe('example.com')
    expect(parsed?.site?.wildcardDisplay).toBe('example.com')
  })

  it('offers a port on this computer once or always, never a wildcard', () => {
    const local: SiteAccess = {
      ...site,
      host: '127.0.0.1:3000',
      display: '127.0.0.1:3000',
      wildcard: null,
      wildcardDisplay: null,
      localPort: 3000,
    }
    expect(
      siteAnswers(local, true).map(a => [a.choice, a.subdomains, a.labelKey])
    ).toEqual([
      ['allowOnce', false, 'access.site.allowLocalOnce'],
      ['allowSaved', false, 'access.site.allowLocalAlways'],
    ])
    // A pack's agent: once only
    expect(siteAnswers(local, false).map(a => a.choice)).toEqual(['allowOnce'])
  })

  it('reads the local port from the request', () => {
    const parsed = parseAccessRequest({
      agent: 'a',
      family: 'site',
      site: { host: '127.0.0.1:3000', localPort: 3000 },
    })
    expect(parsed?.site?.localPort).toBe(3000)
  })
})

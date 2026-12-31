import { describe, expect, it } from 'vitest'
import type { EntryKind, EntryView } from '@/lib/bindings'
import {
  changeOf,
  draftOf,
  draftProblem,
  emptyDraft,
  entryLabel,
  entrySummary,
  entryWarning,
  fieldsOf,
  filterEntries,
  headerPreset,
  isAgentEntry,
  isBoundHost,
  isLoginAddress,
  minutesLeft,
  needsTypedName,
  newEntryOf,
  parseHosts,
  passwordProblem,
  rulesOf,
  shows,
  siteOf,
  skipReasonKey,
  unlockChoices,
} from './lock-box-model'

const entry = (patch: Partial<EntryView> = {}): EntryView => ({
  id: 'token.1',
  kind: 'token',
  name: 'github',
  title: null,
  username: null,
  url: null,
  hasNotes: false,
  rules: {
    kind: 'token',
    hosts: ['api.github.com'],
    agents: ['writer'],
    lock: 'ask',
    unlockMinutes: 15,
    header: { name: 'authorization', prefix: 'Bearer ' },
    auth: 'header',
  },
  stored: true,
  createdAt: 1,
  updatedAt: 1,
  lastUsedAt: null,
  lastUsedBy: null,
  lastUsedHost: null,
  unlockedUntil: null,
  ...patch,
})

const login = (patch: Partial<EntryView> = {}): EntryView =>
  entry({
    id: 'login.1',
    kind: 'login',
    name: null,
    title: 'GitHub',
    username: 'ada',
    url: 'https://github.com',
    rules: {
      kind: 'login',
      hosts: ['github.com'],
      agents: [],
      lock: 'ask',
      unlockMinutes: 15,
      header: null,
      auth: 'header',
    },
    ...patch,
  })

describe('what each kind asks for', () => {
  it('shows KeePass-like fields for each kind', () => {
    expect(fieldsOf('login')).toEqual([
      'title',
      'username',
      'value',
      'url',
      'notes',
    ])
    expect(fieldsOf('apiKey')).toEqual(fieldsOf('token'))
    expect(fieldsOf('apiKey')).toEqual([
      'name',
      'value',
      'sites',
      'agents',
      'lock',
      'header',
    ])
    expect(fieldsOf('sshKey')).toEqual(['name', 'value', 'notes'])
    expect(fieldsOf('note')).toEqual(['title', 'value'])
  })

  it('sends only the fields its kind shows, and plain rules for all but keys', () => {
    const typed = {
      ...emptyDraft('login'),
      name: 'ignored',
      title: ' GitHub ',
      username: ' ada ',
      value: 'pw',
      url: ' github.com ',
      notes: ' note ',
      hosts: 'api.github.com',
      agents: ['writer'],
      lock: 'open' as const,
    }
    expect(newEntryOf(typed)).toEqual({
      kind: 'login',
      name: null,
      title: 'GitHub',
      username: 'ada',
      value: 'pw',
      url: 'github.com',
      notes: 'note',
      rules: {
        kind: 'login',
        hosts: [],
        agents: [],
        lock: 'ask',
        unlockMinutes: 15,
        header: null,
        auth: 'header',
      },
    })
    const note = newEntryOf({
      ...emptyDraft('note'),
      title: 'Wifi',
      value: 'a\nb',
      notes: 'ignored',
    })
    expect([note.title, note.name, note.notes, note.value]).toEqual([
      'Wifi',
      null,
      null,
      'a\nb',
    ])
  })

  it('asks each time by default and puts a key in a Bearer header', () => {
    const rules = rulesOf({ ...emptyDraft('apiKey'), name: 'github' })
    expect(rules.lock).toBe('ask')
    expect(rules.header).toEqual({ name: 'authorization', prefix: 'Bearer ' })
    expect(rules.hosts).toEqual([])
  })

  it('keeps a secret left blank out of a change, so the core keeps it', () => {
    const draft = draftOf(login())
    expect(draft.value).toBe('')
    expect(changeOf('login.1', draft).value).toBeNull()
    expect(changeOf('login.1', { ...draft, value: 'new-pw' }).value).toBe(
      'new-pw'
    )
    // Blank notes are sent as null: the core keeps the saved notes
    expect(changeOf('login.1', draft).notes).toBeNull()
    expect(changeOf('login.1', draft)).toMatchObject({
      id: 'login.1',
      title: 'GitHub',
      username: 'ada',
      url: 'https://github.com',
    })
  })

  it('reads a saved key back into the form it was made with', () => {
    const form = draftOf(entry())
    expect(form.header).toBe('bearer')
    expect(form.name).toBe('github')
    expect(rulesOf(form)).toEqual(entry().rules)
    expect(headerPreset({ name: 'x-api-key', prefix: '' }).preset).toBe(
      'apiKey'
    )
    expect(headerPreset({ name: 'x-token', prefix: 'Token ' })).toEqual({
      preset: 'custom',
      name: 'x-token',
      prefix: 'Token ',
    })
    expect(headerPreset(null).preset).toBe('none')
  })
})

describe('what the form says early', () => {
  it('reads sites one per line or comma, lowercase, once each', () => {
    expect(
      parseHosts('API.github.com\n, api.github.com ,*.example.com\n')
    ).toEqual(['api.github.com', '*.example.com'])
  })

  it('reduces a pasted address to its host and drops the port', () => {
    expect(
      parseHosts(
        'https://Foo.google.com:8443/path?q=1\napi.github.com:443, https://*.google.com/x'
      )
    ).toEqual(['foo.google.com', 'api.github.com', '*.google.com'])
    // Not an address: left for the check to refuse
    expect(parseHosts('user@api.github.com')).toEqual(['user@api.github.com'])
  })

  it('takes a site name or a *. pattern, never a bare wildcard', () => {
    for (const ok of ['api.github.com', '*.example.com', 'bücher.de'])
      expect(isBoundHost(ok)).toBe(true)
    for (const bad of [
      'https://api.github.com',
      'api.github.com:443',
      'api.github.com/x',
      'user@api.github.com',
      '*',
      '*.com',
      'com',
      'api.github.com.',
      'a.*.example.com',
      '*example.com',
      '**.example.com',
    ])
      expect(isBoundHost(bad)).toBe(false)
    for (const pasted of [
      'https://api.github.com',
      'api.github.com:443',
      'api.github.com/x',
    ])
      expect(parseHosts(pasted).every(isBoundHost), pasted).toBe(true)
  })

  it('takes a login address as a site or an https address only', () => {
    for (const ok of [
      'github.com',
      'https://github.com/login?x=1',
      'https://github.com:8443/login',
      '*.github.com',
      'https://*.github.com/',
    ])
      expect(isLoginAddress(ok), ok).toBe(true)
    for (const bad of [
      'http://github.com',
      'ftp://x.com',
      'x',
      '*',
      '*example.com',
    ])
      expect(isLoginAddress(bad), bad).toBe(false)
  })

  it('says early what the core will refuse, for each kind', () => {
    const key = {
      ...emptyDraft('apiKey'),
      name: 'github',
      value: 'v',
      hosts: 'api.github.com',
    }
    expect(draftProblem(key, true)).toBeNull()
    expect(draftProblem({ ...key, value: '' }, false)).toBeNull()
    expect(draftProblem({ ...key, name: 'Has Space' }, true)).toBe(
      'lockBox.problem.name'
    )
    expect(draftProblem({ ...key, value: ' ' }, true)).toBe(
      'lockBox.problem.value'
    )
    expect(draftProblem({ ...key, value: 'a\nb' }, true)).toBe(
      'lockBox.problem.valueLines'
    )
    // A pasted address is reduced to its host
    expect(draftProblem({ ...key, hosts: 'https://x.com/a' }, true)).toBeNull()
    expect(draftProblem({ ...key, hosts: 'user@x.com' }, true)).toBe(
      'lockBox.problem.host'
    )
    expect(draftProblem({ ...key, hosts: '*' }, true)).toBe(
      'lockBox.problem.host'
    )
    expect(
      draftProblem({ ...key, header: 'custom', customHeader: 'a b' }, true)
    ).toBe('lockBox.problem.header')

    const typedLogin = {
      ...emptyDraft('login'),
      username: 'ada',
      value: 'pw',
    }
    expect(draftProblem(typedLogin, true)).toBeNull()
    expect(draftProblem({ ...typedLogin, username: '' }, true)).toBe(
      'lockBox.problem.username'
    )
    // Editing: a blank username or password means "keep it"
    expect(
      draftProblem({ ...typedLogin, username: '', value: '' }, false)
    ).toBeNull()
    expect(draftProblem({ ...typedLogin, value: '' }, true)).toBe(
      'lockBox.problem.secret'
    )
    expect(draftProblem({ ...typedLogin, url: 'http://x.com' }, true)).toBe(
      'lockBox.problem.url'
    )
    expect(draftProblem({ ...typedLogin, url: '' }, true)).toBeNull()

    const ssh = { ...emptyDraft('sshKey'), name: 'deploy', value: 'a\nb' }
    expect(draftProblem(ssh, true)).toBeNull()
    const note = { ...emptyDraft('note'), value: 'text' }
    expect(draftProblem(note, true)).toBe('lockBox.problem.title')
    expect(draftProblem({ ...note, title: 'Wifi' }, true)).toBeNull()
  })
})

describe('a login used by agents for HTTP basic', () => {
  const typed = {
    ...emptyDraft('login'),
    username: 'ada',
    value: 'pw',
    url: 'internal.example.com',
    basic: true,
    name: 'Internal',
    agents: ['writer'],
    lock: 'open' as const,
  }

  it('shows a name, agents and a lock level only once the toggle is on', () => {
    for (const field of ['name', 'agents', 'lock'] as const) {
      expect(shows('login', field)).toBe(false)
      expect(shows('login', field, true)).toBe(true)
    }
    // The toggle is for a login only
    expect(shows('note', 'name', true)).toBe(false)
    expect(shows('note', 'agents', true)).toBe(false)
  })

  it('sends a name and basic rules, and no header or sites (the core binds the address)', () => {
    expect(newEntryOf(typed)).toMatchObject({
      kind: 'login',
      name: 'Internal',
      url: 'internal.example.com',
      rules: {
        kind: 'login',
        hosts: [],
        agents: ['writer'],
        lock: 'open',
        header: null,
        auth: 'basic',
      },
    })
    // Off: unnamed and plain, whatever else was typed
    expect(newEntryOf({ ...typed, basic: false })).toMatchObject({
      name: null,
      rules: { agents: [], lock: 'ask', auth: 'header' },
    })
  })

  it('needs a valid name and the login address, and no colon in the username', () => {
    expect(draftProblem(typed, true)).toBeNull()
    expect(draftProblem({ ...typed, name: 'Bad Name!' }, true)).toBe(
      'lockBox.problem.name'
    )
    expect(draftProblem({ ...typed, url: '' }, true)).toBe(
      'lockBox.problem.basicSite'
    )
    expect(draftProblem({ ...typed, username: 'a:b' }, true)).toBe(
      'lockBox.problem.basicColon'
    )
    // A plain login needs none of it
    expect(
      draftProblem({ ...typed, basic: false, name: '', url: '' }, true)
    ).toBeNull()
  })

  it('needs no name: left empty, the login goes by its site', () => {
    const unnamed = { ...typed, name: '  ' }
    expect(draftProblem(unnamed, true)).toBeNull()
    expect(newEntryOf(unnamed)).toMatchObject({ name: '' })
    const address = 'https://Wiki.corp.example:8443/x'
    expect(draftProblem({ ...unnamed, url: address }, true)).toBeNull()
    // No site yet: the missing site is the problem, not the name
    expect(draftProblem({ ...unnamed, url: '' }, true)).toBe(
      'lockBox.problem.basicSite'
    )
  })

  it('needs a typed name for a pattern site or one too long to be a name', () => {
    expect(siteOf('https://Wiki.corp.example:8443/x')).toBe('wiki.corp.example')
    expect(needsTypedName('wiki.corp.example')).toBe(false)
    expect(needsTypedName('*.corp.example')).toBe(true)
    expect(needsTypedName(`${'a'.repeat(60)}.corp.example`)).toBe(true)
    const unnamed = { ...typed, name: '' }
    expect(draftProblem({ ...unnamed, url: '*.corp.example' }, true)).toBe(
      'lockBox.problem.basicNameNeeded'
    )
    expect(
      draftProblem({ ...unnamed, url: '*.corp.example', name: 'corp' }, true)
    ).toBeNull()
  })

  it('reads back from a saved entry, and counts as usable by an agent', () => {
    const saved = login({
      name: 'internal',
      rules: { ...login().rules, auth: 'basic', agents: ['writer'] },
    })
    expect(draftOf(saved)).toMatchObject({
      basic: true,
      name: 'internal',
      agents: ['writer'],
    })
    expect(draftOf(login()).basic).toBe(false)
    expect(rulesOf(draftOf(saved)).auth).toBe('basic')
    expect(isAgentEntry(saved)).toBe(true)
    expect(isAgentEntry(login())).toBe(false)
    expect(isAgentEntry(entry())).toBe(true)
    expect(entryWarning(saved)).toBeNull()
    expect(
      entryWarning({ ...saved, rules: { ...saved.rules, agents: [] } })
    ).toBe('lockBox.warning.noAgents')
  })
})

describe('the list', () => {
  const entries = [
    entry({ id: 'token.2', name: 'zeta' }),
    login(),
    entry({
      id: 'note.1',
      kind: 'note',
      name: null,
      title: 'Wifi',
      rules: { ...entry().rules, kind: 'note', hosts: [], agents: [] },
    }),
  ]

  it('filters by kind and sorts by what each is called', () => {
    expect(filterEntries(entries, 'all').map(entryLabel)).toEqual([
      'GitHub',
      'Wifi',
      'zeta',
    ])
    const kinds = (kind: EntryKind) =>
      filterEntries(entries, kind).map(found => found.id)
    expect(kinds('login')).toEqual(['login.1'])
    expect(kinds('note')).toEqual(['note.1'])
    expect(kinds('sshKey')).toEqual([])
  })

  it('labels an entry by its name, else its title, else its site', () => {
    expect(entryLabel(entry())).toBe('github')
    expect(entryLabel(login())).toBe('GitHub')
    expect(entryLabel(login({ title: null }))).toBe('github.com')
    expect(
      entryLabel(login({ title: null, rules: { ...login().rules, hosts: [] } }))
    ).toBe('login.1')
  })

  it('summarizes a login by username and site, a key by its sites', () => {
    expect(entrySummary(login())).toEqual(['ada', 'github.com'])
    expect(entrySummary(entry())).toEqual(['api.github.com'])
    expect(entrySummary(entries[2] as EntryView)).toEqual([])
  })

  it('warns about an entry that can never be used', () => {
    expect(entryWarning(entry())).toBeNull()
    expect(entryWarning(entry({ stored: false }))).toBe(
      'lockBox.warning.missing'
    )
    expect(
      entryWarning(entry({ rules: { ...entry().rules, hosts: [] } }))
    ).toBe('lockBox.warning.noSites')
    expect(
      entryWarning(entry({ rules: { ...entry().rules, agents: [] } }))
    ).toBe('lockBox.warning.noAgents')
    expect(
      entryWarning(entry({ rules: { ...entry().rules, header: null } }))
    ).toBe('lockBox.warning.noHeader')
    expect(entryWarning(login())).toBeNull()
    expect(
      entryWarning(login({ rules: { ...login().rules, hosts: [] } }))
    ).toBe('lockBox.warning.loginNoSite')
    expect(entryWarning(entries[2] as EntryView)).toBeNull()
  })
})

describe("the box's own lock", () => {
  it('wants 12 characters or 5 words, typed the same twice', () => {
    expect(passwordProblem('abcdefghijkl', 'abcdefghijkl')).toBeNull()
    expect(passwordProblem('a b c d e', 'a b c d e')).toBeNull()
    expect(passwordProblem('short', 'short')).toBe('lockBox.vault.problem.weak')
    expect(passwordProblem('            ', '            ')).toBe(
      'lockBox.vault.problem.weak'
    )
    expect(passwordProblem('abcdefghijkl', 'abcdefghijkm')).toBe(
      'lockBox.vault.problem.different'
    )
  })

  it('counts whole minutes left, at least one', () => {
    expect(minutesLeft(10 * 60_000, 0)).toBe(10)
    expect(minutesLeft(9 * 60_000 + 1, 0)).toBe(10)
    expect(minutesLeft(1, 0)).toBe(1)
  })

  it('offers the saved unlock time among the choices', () => {
    expect(unlockChoices(15)).toEqual([5, 15, 30, 60, 120, 240])
    expect(unlockChoices(45)).toEqual([5, 15, 30, 45, 60, 120, 240])
  })

  it('names why a CSV row was skipped', () => {
    expect(skipReasonKey('notHttps')).toBe('lockBox.passwords.skip.notHttps')
  })
})

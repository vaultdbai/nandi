/**
 * Settings › Lock box: the pure rules the view follows. The core checks
 * every rule again when an entry is saved and each time a key is released
 * (`services::lock_box`); this only shapes the form and says early what
 * it will refuse.
 */
import type {
  EntryChange,
  EntryKind,
  EntryView,
  KeyHeader,
  KeyRules,
  LockLevel,
  NewEntry,
  SecondStep,
  SkipReason,
} from '@/lib/bindings'
import { hostAndPort, withoutPort } from '@/lib/site-pattern'

export const ENTRY_KINDS: EntryKind[] = [
  'login',
  'apiKey',
  'token',
  'sshKey',
  'note',
]
/** The list's filter: every entry, or one kind */
export type KindFilter = 'all' | EntryKind
export const KIND_FILTERS: KindFilter[] = ['all', ...ENTRY_KINDS]
export const LOCK_LEVELS: LockLevel[] = ['open', 'ask', 'locked']
export const UNLOCK_MINUTES = [5, 15, 60, 240] as const
export const DEFAULT_UNLOCK_MINUTES = 15

/** An API key or a token: the kinds an agent can use at its sites */
export function isKeyKind(kind: EntryKind): boolean {
  return kind === 'apiKey' || kind === 'token'
}

/**
 * Whether an agent can use the entry by name: an API key, a token, or a
 * login set up for HTTP basic
 */
export function isAgentEntry(entry: EntryView): boolean {
  return (
    isKeyKind(entry.kind) ||
    (entry.kind === 'login' && entry.rules.auth === 'basic')
  )
}

/** How the proxy puts the key in a request */
export type HeaderPreset = 'bearer' | 'apiKey' | 'custom' | 'none'

export const HEADER_PRESETS: HeaderPreset[] = [
  'bearer',
  'apiKey',
  'custom',
  'none',
]

// --- What each kind asks for -------------------------------------------------

/** A field the form can show */
export type FieldId =
  | 'title'
  | 'name'
  | 'username'
  | 'value'
  | 'url'
  | 'notes'
  | 'sites'
  | 'agents'
  | 'lock'
  | 'header'

/** The fields of each kind, in the order the form shows them (KeePass-like) */
const FIELDS: Record<EntryKind, FieldId[]> = {
  login: ['title', 'username', 'value', 'url', 'notes'],
  apiKey: ['name', 'value', 'sites', 'agents', 'lock', 'header'],
  token: ['name', 'value', 'sites', 'agents', 'lock', 'header'],
  sshKey: ['name', 'value', 'notes'],
  note: ['title', 'value'],
}

export function fieldsOf(kind: EntryKind): FieldId[] {
  return FIELDS[kind]
}

/** What a login shows more when agents use it for HTTP basic: a name (optional: the site's address), and who */
const BASIC_FIELDS: FieldId[] = ['name', 'agents', 'lock']

/**
 * Whether the form shows `field` for `kind`. `basic`: the login is used by
 * agents for HTTP basic (its site is the login's own address).
 */
export function shows(kind: EntryKind, field: FieldId, basic = false): boolean {
  return (
    FIELDS[kind].includes(field) ||
    (kind === 'login' && basic && BASIC_FIELDS.includes(field))
  )
}

/** A private key and a note are many lines; a password, key and token one */
export function isMultiline(kind: EntryKind): boolean {
  return kind === 'sshKey' || kind === 'note'
}

/** The i18n key of a field's label, which depends on the kind for the value */
export function fieldLabelKey(field: FieldId, kind: EntryKind): string {
  switch (field) {
    case 'value':
      if (kind === 'login') return 'lockBox.field.password'
      if (kind === 'sshKey') return 'lockBox.field.privateKey'
      if (kind === 'note') return 'lockBox.field.notes'
      return 'lockBox.value'
    case 'title':
      return 'lockBox.field.title'
    case 'name':
      return 'lockBox.name'
    case 'username':
      return 'lockBox.field.username'
    case 'url':
      return 'lockBox.field.url'
    case 'notes':
      return 'lockBox.field.notes'
    case 'sites':
      return 'lockBox.sites'
    case 'agents':
      return 'lockBox.agents'
    case 'lock':
      return 'lockBox.lockLabel'
    case 'header':
      return 'lockBox.headerLabel'
  }
}

// --- The form ----------------------------------------------------------------

/** What the form edits */
export interface EntryDraft {
  kind: EntryKind
  /** A key's handle, an SSH key's name */
  name: string
  title: string
  username: string
  /** The secret, typed once; blank when editing means "keep it" */
  value: string
  url: string
  notes: string
  /** One site per line or comma */
  hosts: string
  agents: string[]
  lock: LockLevel
  unlockMinutes: number
  header: HeaderPreset
  customHeader: string
  customPrefix: string
  /** A login only: agents use it by name for HTTP basic */
  basic: boolean
}

export function emptyDraft(kind: EntryKind = 'login'): EntryDraft {
  return {
    kind,
    name: '',
    title: '',
    username: '',
    value: '',
    url: '',
    notes: '',
    hosts: '',
    agents: [],
    lock: 'ask',
    unlockMinutes: DEFAULT_UNLOCK_MINUTES,
    header: 'bearer',
    customHeader: '',
    customPrefix: '',
    basic: false,
  }
}

/** The preset a saved header reads as */
export function headerPreset(header: KeyHeader | null | undefined): {
  preset: HeaderPreset
  name: string
  prefix: string
} {
  if (!header) return { preset: 'none', name: '', prefix: '' }
  const prefix = header.prefix ?? ''
  if (header.name === 'authorization' && prefix === 'Bearer ')
    return { preset: 'bearer', name: '', prefix: '' }
  if (header.name === 'x-api-key' && prefix === '')
    return { preset: 'apiKey', name: '', prefix: '' }
  return { preset: 'custom', name: header.name, prefix }
}

/** The form for a saved entry: its secrets stay out of it */
export function draftOf(entry: EntryView): EntryDraft {
  const header = headerPreset(entry.rules.header)
  return {
    ...emptyDraft(entry.kind),
    name: entry.name ?? '',
    title: entry.title ?? '',
    username: entry.username ?? '',
    url: entry.url ?? '',
    hosts: entry.rules.hosts.join('\n'),
    agents: [...entry.rules.agents],
    lock: entry.rules.lock ?? 'ask',
    unlockMinutes: entry.rules.unlockMinutes ?? DEFAULT_UNLOCK_MINUTES,
    header: header.preset,
    customHeader: header.name,
    customPrefix: header.prefix,
    basic: entry.kind === 'login' && entry.rules.auth === 'basic',
  }
}

/**
 * The sites typed, one per line or comma, lowercase, once each. A pasted
 * address is reduced to its host: the Lock box keeps no port.
 */
export function parseHosts(text: string): string[] {
  return [
    ...new Set(
      text
        .split(/[\n,]/)
        .map(host => withoutPort(hostAndPort(host)).toLowerCase())
        .filter(Boolean)
    ),
  ]
}

function headerOf(draft: EntryDraft): KeyHeader | null {
  switch (draft.header) {
    case 'bearer':
      return { name: 'authorization', prefix: 'Bearer ' }
    case 'apiKey':
      return { name: 'x-api-key', prefix: '' }
    case 'custom':
      return {
        name: draft.customHeader.trim().toLowerCase(),
        prefix: draft.customPrefix,
      }
    case 'none':
      return null
  }
}

/** The rules the core gets: only an API key or a token has any to set */
export function rulesOf(draft: EntryDraft): KeyRules {
  // A login for HTTP basic: its site is its address (the core binds it)
  if (draft.kind === 'login' && draft.basic) {
    return {
      kind: 'login',
      hosts: [],
      agents: draft.agents,
      lock: draft.lock,
      unlockMinutes: draft.unlockMinutes,
      header: null,
      auth: 'basic',
    }
  }
  if (!isKeyKind(draft.kind)) {
    return {
      kind: draft.kind,
      hosts: [],
      agents: [],
      lock: 'ask',
      unlockMinutes: DEFAULT_UNLOCK_MINUTES,
      header: null,
      auth: 'header',
    }
  }
  return {
    kind: draft.kind,
    hosts: parseHosts(draft.hosts),
    agents: draft.agents,
    lock: draft.lock,
    unlockMinutes: draft.unlockMinutes,
    header: headerOf(draft),
    auth: 'header',
  }
}

/** The text trimmed, or `null` when it is blank */
function blank(text: string): string | null {
  const trimmed = text.trim()
  return trimmed === '' ? null : trimmed
}

/** What the core gets to add an entry: only the fields its kind shows */
export function newEntryOf(draft: EntryDraft): NewEntry {
  const { kind } = draft
  return {
    kind,
    name: shows(kind, 'name', draft.basic) ? draft.name.trim() : null,
    title: shows(kind, 'title') ? blank(draft.title) : null,
    username: shows(kind, 'username') ? blank(draft.username) : null,
    value: draft.value,
    url: shows(kind, 'url') ? blank(draft.url) : null,
    notes: shows(kind, 'notes') ? blank(draft.notes) : null,
    rules: rulesOf(draft),
  }
}

/**
 * What the core gets to change an entry. A secret left blank is sent as
 * `null`: the core keeps what it has.
 */
export function changeOf(id: string, draft: EntryDraft): EntryChange {
  const added = newEntryOf(draft)
  return {
    id,
    name: added.name,
    title: added.title,
    username: added.username,
    value: draft.value.trim() === '' ? null : draft.value,
    url: added.url,
    notes: added.notes,
    rules: added.rules,
  }
}

const NAME = /^[a-z0-9][a-z0-9._-]{0,63}$/
/** The longest name the core keeps (`MAX_NAME_CHARS`) */
const MAX_NAME_CHARS = 64
/** A bound site as kept: a name, or `*.` and a name; no scheme, port or path */
const HOST = /^(\*\.)?([^\s:/@?#*.]+\.)+[^\s:/@?#*.]+$/

/** Whether `host` looks like a site the core will accept */
export function isBoundHost(host: string): boolean {
  return HOST.test(host)
}

/**
 * A login's address: `github.com`, `*.github.com`, or an https address;
 * never another scheme
 */
export function isLoginAddress(address: string): boolean {
  const text = address.trim()
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(text) && !/^https:\/\//i.test(text))
    return false
  return HOST.test(withoutPort(hostAndPort(text)))
}

/** A login address reduced to its site: `https://Wiki.corp.example:8443/x` is `wiki.corp.example` */
export function siteOf(address: string): string {
  return withoutPort(hostAndPort(address.trim())).toLowerCase()
}

/**
 * Whether an HTTP basic login at `address` can't go by its site's address
 * and needs a name typed: a `*.` site, or an address longer than a name
 */
export function needsTypedName(address: string): boolean {
  const site = siteOf(address)
  return site.startsWith('*.') || site.length > MAX_NAME_CHARS
}

/**
 * The i18n key of why the form can't be saved, or `null`. `adding`: the
 * secrets are typed for the first time, so they can't be blank.
 */
export function draftProblem(
  draft: EntryDraft,
  adding: boolean
): string | null {
  const { kind } = draft
  if (shows(kind, 'name', draft.basic)) {
    const name = draft.name.trim().toLowerCase()
    // A login's name is optional: left empty, it is the site's address
    if (kind === 'login' && name === '') {
      if (needsTypedName(draft.url)) return 'lockBox.problem.basicNameNeeded'
    } else if (!NAME.test(name)) {
      return 'lockBox.problem.name'
    }
  }
  if (kind === 'note' && !draft.title.trim()) return 'lockBox.problem.title'
  if (adding && shows(kind, 'username') && !draft.username.trim())
    return 'lockBox.problem.username'
  if (kind === 'login' && draft.basic) {
    if (!draft.url.trim()) return 'lockBox.problem.basicSite'
    if (draft.username.includes(':')) return 'lockBox.problem.basicColon'
  }
  if (adding && !draft.value.trim())
    return isKeyKind(kind) ? 'lockBox.problem.value' : 'lockBox.problem.secret'
  if (!isMultiline(kind) && /[\r\n]/.test(draft.value.trim()))
    return 'lockBox.problem.valueLines'
  if (shows(kind, 'url') && draft.url.trim() && !isLoginAddress(draft.url))
    return 'lockBox.problem.url'
  if (shows(kind, 'sites') && !parseHosts(draft.hosts).every(isBoundHost))
    return 'lockBox.problem.host'
  if (
    shows(kind, 'header') &&
    draft.header === 'custom' &&
    !/^[a-z0-9_-]+$/i.test(draft.customHeader)
  )
    return 'lockBox.problem.header'
  return null
}

/** The i18n key of a key's lock level */
export function lockKey(lock: LockLevel | undefined): string {
  return `lockBox.lock.${lock ?? 'ask'}`
}

// --- The list ----------------------------------------------------------------

/** What the list calls an entry: its name, else its title, else its site */
export function entryLabel(entry: EntryView): string {
  return entry.name ?? entry.title ?? entry.rules.hosts[0] ?? entry.id
}

/** The entries of one kind, or all of them, by what the person calls them */
export function filterEntries(
  entries: EntryView[],
  filter: KindFilter
): EntryView[] {
  return entries
    .filter(entry => filter === 'all' || entry.kind === filter)
    .sort((a, b) => entryLabel(a).localeCompare(entryLabel(b)))
}

/** A login's username and site, or a key's sites: the list's second line */
export function entrySummary(entry: EntryView): string[] {
  const parts: string[] = []
  if (entry.kind === 'login') {
    if (entry.username) parts.push(entry.username)
    if (entry.rules.hosts[0]) parts.push(entry.rules.hosts[0])
  } else if (isKeyKind(entry.kind)) {
    parts.push(...entry.rules.hosts)
  }
  return parts
}

/** Whether an entry can't be used at all, and why (an i18n key) */
export function entryWarning(entry: EntryView): string | null {
  if (!entry.stored) return 'lockBox.warning.missing'
  if (entry.kind === 'login') {
    if (entry.rules.hosts.length === 0) return 'lockBox.warning.loginNoSite'
    if (entry.rules.auth === 'basic' && entry.rules.agents.length === 0)
      return 'lockBox.warning.noAgents'
    return null
  }
  if (!isKeyKind(entry.kind)) return null
  if (entry.rules.hosts.length === 0) return 'lockBox.warning.noSites'
  if (entry.rules.agents.length === 0) return 'lockBox.warning.noAgents'
  if (!entry.rules.header) return 'lockBox.warning.noHeader'
  return null
}

// --- The box's own lock ------------------------------------------------------

/** The box's password: 12 characters or more, or 5 words or more */
export const MIN_PASSWORD_CHARS = 12
export const MIN_PASSWORD_WORDS = 5
/** How long the box stays unlocked: the choices (1 to 240 in the core) */
export const BOX_UNLOCK_MINUTES = [5, 15, 30, 60, 120, 240] as const
/** What the person types to reset the box (the core checks it too) */
export const RESET_CONFIRM = 'RESET'

/**
 * The i18n key of why `password` can't lock the box, or `null`. `again`
 * is the password typed a second time.
 */
export function passwordProblem(
  password: string,
  again: string
): string | null {
  const words = password.trim().split(/\s+/).filter(Boolean).length
  const strong =
    password.trim() !== '' &&
    ([...password].length >= MIN_PASSWORD_CHARS || words >= MIN_PASSWORD_WORDS)
  if (!strong) return 'lockBox.vault.problem.weak'
  if (password !== again) return 'lockBox.vault.problem.different'
  return null
}

/** Whole minutes until `until` (epoch ms), at least 1 while it is ahead */
export function minutesLeft(until: number, now: number): number {
  return Math.max(1, Math.ceil((until - now) / 60_000))
}

/** The unlock choices, with the saved time among them */
export function unlockChoices(saved: number): number[] {
  return [...new Set([...BOX_UNLOCK_MINUTES, saved])].sort((a, b) => a - b)
}

/** The i18n key of what unlocking asks for after the password */
export function secondStepKey(step: SecondStep): string {
  return `lockBox.vault.secondStep.${step}`
}

/** The i18n key of why a CSV row was skipped */
export function skipReasonKey(reason: SkipReason): string {
  return `lockBox.passwords.skip.${reason}`
}

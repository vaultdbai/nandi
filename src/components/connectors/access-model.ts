/**
 * A `connector_access` approval in plain words: who wants what (a
 * connector, or a site a browser pilot wants to open), which answers it
 * offers, and what was chosen. Pure: the access card, the Inbox
 * summary and their tests read from these (`services/access.rs`
 * `AccessRequest` is the args' shape).
 */

import type { AccessChoice, GrantAccess } from '@/lib/bindings'

/** The approval tool a call without a grant asks through */
export const ACCESS_TOOL = 'connector_access'

export type AccessFamily =
  | 'email'
  | 'calendar'
  | 'files'
  | 'connector'
  | 'site'
  /** A write into a shared folder the agent may only read; its one
   *  connector is the folder (`services/folder_writes.rs`) */
  | 'folder'

export interface AccessConnector {
  id: string
  name: string
}

/** A website a browser pilot asked to open (`SiteAccess` in Rust) */
export interface SiteAccess {
  /** As the browser sends it (punycode for an international name) */
  host: string
  /** As people read it (decoded) */
  display: string
  pilot: string
  /** Why the agent wants the page, in its words */
  reason: string | null
  /** Always allow can write it into the agent (not a pack's agent) */
  canSave: boolean
  /** As decided: the grant covers its subdomains too */
  subdomains: boolean
  /** More hosts the same yes allows: the others the page needed */
  also: string[]
  /** The registrable domain a wildcard yes covers; null: none is offered */
  wildcard: string | null
  /** `wildcard` as people read it */
  wildcardDisplay: string | null
  /** A port on this computer (`host` is `127.0.0.1:<port>`): the card says
   *  "this computer, port N" and offers no wildcard */
  localPort: number | null
}

/** The args of a `connector_access` approval */
export interface AccessRequest {
  agent: string
  family: AccessFamily
  connectors: AccessConnector[]
  access: GrantAccess
  tool: string
  details: string[]
  askEveryTime: boolean
  choice: AccessChoice | null
  decidedBy: string | null
  /** For family `site` */
  site: SiteAccess | null
  /** For family `email`: the mailboxes the call reaches, by address */
  mailboxes: string[]
  /** For family `email`, once allowed for the agent: the mailboxes its grant covers (null: every one) */
  grantedMailboxes: string[] | null
}

const FAMILIES: readonly AccessFamily[] = [
  'email',
  'calendar',
  'files',
  'connector',
  'site',
  'folder',
]
const CHOICES: readonly AccessChoice[] = [
  'allowOnce',
  'allowLocal',
  'allowSaved',
  'deny',
]

function text(value: unknown): string {
  return typeof value === 'string' ? value.trim() : ''
}

function parseSite(value: unknown): SiteAccess | null {
  if (typeof value !== 'object' || value === null) return null
  const raw = value as Record<string, unknown>
  const host = text(raw.host)
  if (!host) return null
  return {
    host,
    display: text(raw.display) || host,
    pilot: text(raw.pilot),
    reason: text(raw.reason) || null,
    canSave: raw.canSave === true,
    subdomains: raw.subdomains === true,
    also: Array.isArray(raw.also)
      ? raw.also.filter((h): h is string => typeof h === 'string' && h !== '')
      : [],
    wildcard: text(raw.wildcard) || null,
    wildcardDisplay: text(raw.wildcardDisplay) || text(raw.wildcard) || null,
    localPort: typeof raw.localPort === 'number' ? raw.localPort : null,
  }
}

/** The args as an access request, or null when they aren't one */
export function parseAccessRequest(args: unknown): AccessRequest | null {
  if (typeof args !== 'object' || args === null) return null
  const raw = args as Record<string, unknown>
  const family = FAMILIES.find(f => f === raw.family)
  if (!family) return null
  const connectors = Array.isArray(raw.connectors)
    ? raw.connectors.flatMap((c: unknown) => {
        if (typeof c !== 'object' || c === null) return []
        const entry = c as Record<string, unknown>
        const id = text(entry.id)
        if (!id) return []
        return [{ id, name: text(entry.name) || id }]
      })
    : []
  const choice = CHOICES.find(c => c === raw.choice) ?? null
  const site = parseSite(raw.site)
  if (family === 'site' && !site) return null
  return {
    agent: text(raw.agent),
    family,
    connectors,
    access: raw.access === 'write' ? 'write' : 'read',
    tool: text(raw.tool),
    details: Array.isArray(raw.details)
      ? raw.details.map(text).filter(Boolean)
      : [],
    askEveryTime: raw.askEveryTime === true,
    choice,
    decidedBy: text(raw.decidedBy) || null,
    site,
    mailboxes: addresses(raw.mailboxes),
    grantedMailboxes: Array.isArray(raw.grantedMailboxes)
      ? addresses(raw.grantedMailboxes)
      : null,
  }
}

function addresses(value: unknown): string[] {
  return Array.isArray(value) ? value.map(text).filter(Boolean) : []
}

/**
 * Whether "Allow for this agent" can cover only some of the mailboxes: an
 * email request reaching more than one
 */
export function canChooseMailboxes(request: AccessRequest): boolean {
  return request.family === 'email' && request.mailboxes.length > 1
}

/**
 * The mailboxes to send with the answer: those ticked for an email request
 * with a choice; null otherwise (all it showed). Ticking none is no answer
 */
export function answerMailboxes(
  request: AccessRequest,
  unticked: string[]
): string[] | null {
  if (!canChooseMailboxes(request)) return null
  return request.mailboxes.filter(m => !unticked.includes(m))
}

/** An i18n key under `access.sentence.` and its values */
export interface AccessSentence {
  key:
    | 'emailRead'
    | 'emailWrite'
    | 'calendarRead'
    | 'calendarWrite'
    | 'filesRead'
    | 'filesWrite'
    | 'connectorRead'
    | 'connectorWrite'
    | 'site'
    | 'siteLocal'
    | 'folderWrite'
  values: { agent: string; names: string; port?: number }
}

/** "<Agent> wants to read your email (Outlook)" and the like */
export function accessSentence(
  request: AccessRequest,
  agentName: string
): AccessSentence {
  if (request.site?.localPort != null) {
    return {
      key: 'siteLocal',
      values: { agent: agentName, names: '', port: request.site.localPort },
    }
  }
  if (request.site) {
    return {
      key: 'site',
      values: {
        agent: agentName,
        names: [request.site.display, ...request.site.also].join(', '),
      },
    }
  }
  const access = request.access === 'write' ? 'Write' : 'Read'
  return {
    key: `${request.family}${access}` as AccessSentence['key'],
    values: {
      agent: agentName,
      names: request.connectors.map(c => c.name).join(', '),
    },
  }
}

/**
 * The answers offered: a policy that asks every time allows only once; a
 * site is allowed once or always (when the agent's file can be changed); a
 * shared folder once or always for that folder
 */
export function accessChoices(request: AccessRequest): AccessChoice[] {
  if (request.site) {
    return request.site.canSave
      ? ['allowOnce', 'allowSaved', 'deny']
      : ['allowOnce', 'deny']
  }
  // A folder: Allow once, or Always for this folder (a saved grant)
  if (request.family === 'folder') {
    return request.askEveryTime
      ? ['allowOnce', 'deny']
      : ['allowOnce', 'allowSaved', 'deny']
  }
  return request.askEveryTime
    ? ['allowOnce', 'deny']
    : ['allowOnce', 'allowSaved', 'allowLocal', 'deny']
}

/** "Allow for this agent" keeps the grant saved (backed up) by default */
export const DEFAULT_AGENT_SCOPE: Extract<
  AccessChoice,
  'allowSaved' | 'allowLocal'
> = 'allowSaved'

/**
 * What was decided, as a key under `access.decided.`: the choice in the
 * args when Rust wrote it, else what the approval's status says
 */
export function decidedKey(
  request: AccessRequest,
  status: 'approved' | 'rejected' | 'expired'
): AccessChoice | 'allowed' | 'expired' {
  if (request.choice) return request.choice
  if (status === 'expired') return 'expired'
  return status === 'approved' ? 'allowed' : 'deny'
}

/** The raw host when people read it differently (an international name) */
export function rawSiteHost(site: SiteAccess): string | null {
  return site.host === site.display ? null : site.host
}

/** `pr-reviewer` → "PR Reviewer" (short words are acronyms) */
export function agentLabel(id: string): string {
  return id
    .split(/[-_]/)
    .filter(Boolean)
    .map(word =>
      word.length <= 2
        ? word.toUpperCase()
        : `${word[0]?.toUpperCase() ?? ''}${word.slice(1)}`
    )
    .join(' ')
}

/** One button of a site card: a choice, for the host or its whole domain */
export interface SiteAnswer {
  choice: AccessChoice
  /** The yes covers the registrable domain and its subdomains */
  subdomains: boolean
  /** The label's i18n key, taking `host`, `domain` or `count` */
  labelKey:
    | 'access.site.allowHostOnce'
    | 'access.site.allowWildcardOnce'
    | 'access.site.allowHostAlways'
    | 'access.site.allowWildcardAlways'
    | 'access.site.allowLocalOnce'
    | 'access.site.allowLocalAlways'
    | 'access.site.allowAllOnce'
    | 'access.site.allowAllAlways'
}

/**
 * The one-click answers a site card offers: the host, and `*.` its
 * registrable domain when the core offered it (never a public suffix or an
 * internal name), each once and, for an agent whose file can change, always
 */
export function siteAnswers(site: SiteAccess, always: boolean): SiteAnswer[] {
  // A port on this computer: that port, once or always. Never a wildcard.
  if (site.localPort != null) {
    const local: SiteAnswer[] = [
      {
        choice: 'allowOnce',
        subdomains: false,
        labelKey: 'access.site.allowLocalOnce',
      },
    ]
    if (always) {
      local.push({
        choice: 'allowSaved',
        subdomains: false,
        labelKey: 'access.site.allowLocalAlways',
      })
    }
    return local
  }

  // A page that needs more hosts: one yes allows every host the card lists,
  // so it says so, and no wildcard is offered over several sites
  if (site.also.length > 0) {
    const all: SiteAnswer[] = [
      {
        choice: 'allowOnce',
        subdomains: false,
        labelKey: 'access.site.allowAllOnce',
      },
    ]
    if (always) {
      all.push({
        choice: 'allowSaved',
        subdomains: false,
        labelKey: 'access.site.allowAllAlways',
      })
    }
    return all
  }
  const answers: SiteAnswer[] = [
    {
      choice: 'allowOnce',
      subdomains: false,
      labelKey: 'access.site.allowHostOnce',
    },
  ]
  if (site.wildcard) {
    answers.push({
      choice: 'allowOnce',
      subdomains: true,
      labelKey: 'access.site.allowWildcardOnce',
    })
  }
  if (always) {
    answers.push({
      choice: 'allowSaved',
      subdomains: false,
      labelKey: 'access.site.allowHostAlways',
    })
    if (site.wildcard) {
      answers.push({
        choice: 'allowSaved',
        subdomains: true,
        labelKey: 'access.site.allowWildcardAlways',
      })
    }
  }
  return answers
}

/**
 * The site a grant is for, as the person reads it: `www.example.com` is
 * `example.com` (`services/pilots/sites.rs` `grant_hosts` grants the bare
 * name, with `*.example.com` for its subdomains)
 */
export function bareSite(display: string): string {
  const bare = display.startsWith('www.') ? display.slice(4) : display
  return bare.includes('.') ? bare : display
}

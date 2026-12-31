/**
 * Settings › Package registries: what the form holds, checked as Rust's
 * domain checks it (`domain::settings::PackageRegistries`), and which Lock
 * box entries can serve a registry.
 */
import type {
  HostRegistriesFound,
  EntryView,
  PackageRegistries,
  RegistryKind,
} from '@/lib/bindings'

/** The Lock box's allowed-agent value for the registries (`REGISTRIES_AGENT`) */
export const REGISTRIES_AGENT = 'nandi:registries'

/** The form: blank text is "not set" */
export interface RegistriesDraft {
  docker: string
  pipUrl: string
  pipEntry: string
  npmUrl: string
  npmEntry: string
  caFile: string
}

export type DraftProblem =
  | 'registries.problem.dockerHost'
  | 'registries.problem.httpsOnly'
  | 'registries.problem.needsEntry'
  | 'registries.problem.needsUrl'

export function draftFrom(saved: PackageRegistries): RegistriesDraft {
  return {
    docker: saved.docker ?? '',
    pipUrl: saved.pip?.url ?? '',
    pipEntry: saved.pip?.entry ?? '',
    npmUrl: saved.npm?.url ?? '',
    npmEntry: saved.npm?.entry ?? '',
    caFile: saved.ca_file ?? '',
  }
}

/**
 * Whether a registry's Test button is on. The test reads what is saved (the
 * proxy and the Lock box use the saved settings), so it needs that registry
 * saved and its fields unedited.
 */
export function canTest(
  kind: RegistryKind,
  draft: RegistriesDraft,
  saved: PackageRegistries
): boolean {
  const before = draftFrom(saved)
  switch (kind) {
    case 'docker':
      return (
        before.docker !== '' && before.docker.trim() === draft.docker.trim()
      )
    case 'pip':
      return (
        before.pipUrl !== '' &&
        before.pipUrl.trim() === draft.pipUrl.trim() &&
        before.pipEntry.trim() === draft.pipEntry.trim()
      )
    case 'npm':
      return (
        before.npmUrl !== '' &&
        before.npmUrl.trim() === draft.npmUrl.trim() &&
        before.npmEntry.trim() === draft.npmEntry.trim()
      )
  }
}

/** A registry URL a Lock box entry may go to: https on 443, nothing else */
export function isHttpsUrl(text: string): boolean {
  try {
    const url = new URL(text.trim())
    return (
      url.protocol === 'https:' &&
      url.port === '' &&
      url.username === '' &&
      url.password === '' &&
      url.search === '' &&
      url.hash === '' &&
      /[a-z]/i.test(url.hostname) &&
      !url.hostname.includes(':')
    )
  } catch {
    return false
  }
}

/** A Docker registry as `docker login` names it: `host[:port][/path]` */
export function isDockerHost(text: string): boolean {
  const value = text.trim().replace(/\/+$/, '')
  return (
    value.length > 0 &&
    value.length <= 255 &&
    !value.includes('://') &&
    /^[a-z0-9][a-z0-9._-]*(:[1-9][0-9]{0,4})?(\/[a-z0-9._/-]*)?$/i.test(value)
  )
}

function upstreamProblem(url: string, entry: string): DraftProblem | null {
  const [u, e] = [url.trim(), entry.trim()]
  if (!u && !e) return null
  if (!u) return 'registries.problem.needsUrl'
  if (!isHttpsUrl(u)) return 'registries.problem.httpsOnly'
  if (!e) return 'registries.problem.needsEntry'
  return null
}

/** What is wrong with each field, if anything */
export function problems(draft: RegistriesDraft) {
  return {
    docker:
      draft.docker.trim() && !isDockerHost(draft.docker)
        ? ('registries.problem.dockerHost' as const)
        : null,
    pip: upstreamProblem(draft.pipUrl, draft.pipEntry),
    npm: upstreamProblem(draft.npmUrl, draft.npmEntry),
  }
}

/** The draft as it is saved, or null while a field is wrong */
export function registriesFrom(
  draft: RegistriesDraft
): PackageRegistries | null {
  const found = problems(draft)
  if (found.docker || found.pip || found.npm) return null
  const upstream = (url: string, entry: string) =>
    url.trim() ? { url: url.trim(), entry: entry.trim() } : null
  return {
    docker: draft.docker.trim() || null,
    pip: upstream(draft.pipUrl, draft.pipEntry),
    npm: upstream(draft.npmUrl, draft.npmEntry),
    ca_file: draft.caFile.trim() || null,
  }
}

/** Whether the draft differs from what is saved */
export function changed(
  draft: RegistriesDraft,
  saved: PackageRegistries
): boolean {
  const before = draftFrom(saved)
  return (Object.keys(before) as (keyof RegistriesDraft)[]).some(
    key => before[key].trim() !== draft[key].trim()
  )
}

/**
 * The entries a registry may name: API keys, tokens and logins set up for
 * HTTP basic (an Artifactory user and token), with a name. Those that list
 * `nandi:registries` come first; the server checks the rest (sites, header,
 * lock level) when the form is saved.
 */
export function entryChoices(entries: EntryView[]) {
  return entries
    .filter(
      (e): e is EntryView & { name: string } =>
        (e.kind === 'apiKey' ||
          e.kind === 'token' ||
          (e.kind === 'login' && e.rules.auth === 'basic')) &&
        e.name !== null
    )
    .map(e => ({
      name: e.name,
      forRegistries: e.rules.agents.includes(REGISTRIES_AGENT),
    }))
    .sort(
      (a, b) =>
        Number(b.forRegistries) - Number(a.forRegistries) ||
        a.name.localeCompare(b.name)
    )
}

/**
 * The public npm and pip defaults mean "nothing to set". The same list as
 * `PUBLIC_HOSTS` in `domain/host_registries.rs`.
 */
const PUBLIC_UPSTREAMS = [
  'registry.npmjs.org',
  'registry.yarnpkg.com',
  'pypi.org',
  'files.pythonhosted.org',
]

/** What this computer's own config names for `kind`, public defaults left out */
export function detectedUrl(
  found: HostRegistriesFound,
  kind: 'pip' | 'npm'
): { url: string; source: string } | null {
  const registry = found.registries.find(r => r.kind === kind)
  if (!registry) return null
  try {
    const url = new URL(registry.url)
    if (PUBLIC_UPSTREAMS.includes(url.hostname.toLowerCase())) return null
    // Addresses only: no user info, no query
    url.username = ''
    url.password = ''
    url.search = ''
    url.hash = ''
    return { url: url.toString(), source: registry.source }
  } catch {
    return null
  }
}

/**
 * Fills the fields still empty from what this computer already uses, and
 * never overwrites a field that is set. The Lock box entries stay the
 * person's choice.
 */
export function fillFromDetected(
  draft: RegistriesDraft,
  found: HostRegistriesFound
): RegistriesDraft {
  return {
    ...draft,
    docker: draft.docker.trim() ? draft.docker : (found.dockerHosts[0] ?? ''),
    pipUrl: draft.pipUrl.trim()
      ? draft.pipUrl
      : (detectedUrl(found, 'pip')?.url ?? ''),
    npmUrl: draft.npmUrl.trim()
      ? draft.npmUrl
      : (detectedUrl(found, 'npm')?.url ?? ''),
  }
}

/** Whether this computer named anything worth filling in */
export function hasDetected(found: HostRegistriesFound): boolean {
  return (
    found.dockerHosts.length > 0 ||
    detectedUrl(found, 'pip') !== null ||
    detectedUrl(found, 'npm') !== null
  )
}

/** Whether the registry settings name anything yet */
export function anyRegistrySet(saved: PackageRegistries): boolean {
  return Boolean(saved.docker || saved.pip || saved.npm)
}

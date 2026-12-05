/**
 * Which image an agent runs in, as the person chooses it (Settings › Image
 * and New agent). Three choices, saved in agent.md:
 *
 * | Choice    | agent.md                                 | What Nandi does                       |
 * | --------- | ---------------------------------------- | ------------------------------------- |
 * | `default` | neither key                              | Nandi's own image                     |
 * | `local`   | `base_image:` (or `image:` when ready)   | Uses an image already on this machine |
 * | `own`     | `base_image:`                            | Downloads it, adds Nandi's layer      |
 *
 * An image that already has Nandi's sandbox (`nandiReady`) is saved as
 * `image:` and runs as it is; any other gets Nandi's layer on top.
 */
import type { LocalImage } from '@/lib/bindings'

export type ImageChoiceKind = 'default' | 'local' | 'own'

export const IMAGE_CHOICES: readonly ImageChoiceKind[] = [
  'default',
  'local',
  'own',
]

/** The two agent.md keys, `''` when absent */
export interface ImageFields {
  image: string
  baseImage: string
}

export interface ImageChoice {
  kind: ImageChoiceKind
  /** The image reference; `''` for `default` */
  reference: string
}

/** The choice agent.md's keys say, given what's on this machine */
export function choiceFromFields(
  fields: ImageFields,
  local: readonly LocalImage[]
): ImageChoice {
  const reference = fields.baseImage.trim() || fields.image.trim()
  if (!reference) return { kind: 'default', reference: '' }
  const here = local.some(image => image.reference === reference)
  return { kind: here ? 'local' : 'own', reference }
}

/** The agent.md keys a choice saves */
export function fieldsFromChoice(
  choice: ImageChoice,
  local: readonly LocalImage[]
): ImageFields {
  const reference = choice.reference.trim()
  if (choice.kind === 'default' || !reference)
    return { image: '', baseImage: '' }
  const ready =
    choice.kind === 'local' &&
    local.some(image => image.reference === reference && image.nandiReady)
  return ready
    ? { image: reference, baseImage: '' }
    : { image: '', baseImage: reference }
}

/**
 * Whether the person chose "an image on this computer" or "your own image"
 * but hasn't finished: no local image picked, or a typed reference not yet
 * confirmed with "Use this image". Create and Save wait while it is.
 */
export function choiceIncomplete(
  kind: ImageChoiceKind,
  typed: string,
  fields: ImageFields,
  local: readonly LocalImage[]
): boolean {
  const saved = choiceFromFields(fields, local)
  switch (kind) {
    case 'default':
      return false
    case 'local':
      return saved.kind !== 'local'
    case 'own':
      return !saved.reference || typed.trim() !== saved.reference
  }
}

const DIGEST = /^sha256:[0-9a-f]{64}$/i
const CHARS = /^[A-Za-z0-9._\-/:@]+$/

/**
 * Whether `reference` is an image reference agent.md takes (mirrors
 * `domain::agent::image_ref`): an `agentPage.image.errors.*` key, or null
 */
export function referenceError(reference: string): string | null {
  const value = reference.trim()
  if (!value) return 'agentPage.image.errors.required'
  if (value.length > 255) return 'agentPage.image.errors.tooLong'
  if (/\s/.test(value)) return 'agentPage.image.errors.spaces'
  if (/^[-./:@]/.test(value) || /[/:@]$/.test(value))
    return 'agentPage.image.errors.format'
  if (!CHARS.test(value)) return 'agentPage.image.errors.characters'
  const at = value.indexOf('@')
  const name = at === -1 ? value : value.slice(0, at)
  if (at !== -1 && !DIGEST.test(value.slice(at + 1)))
    return 'agentPage.image.errors.digest'
  const colon = name.lastIndexOf(':')
  const path =
    colon !== -1 && !name.slice(colon + 1).includes('/')
      ? name.slice(0, colon)
      : name
  const slash = path.indexOf('/')
  const host = slash === -1 ? '' : path.slice(0, slash)
  const repository =
    host && (/[.:]/.test(host) || host === 'localhost')
      ? path.slice(slash + 1)
      : path
  if (/[A-Z]/.test(repository)) return 'agentPage.image.errors.lowercase'
  return null
}

/** The registry a reference downloads from, for the confirm's words */
export function registryOf(reference: string): string {
  const first = reference.trim().split('/')[0] ?? ''
  const hasHost =
    reference.includes('/') && (/[.:]/.test(first) || first === 'localhost')
  return hasHost ? first.replace(/:\d+$/, '') : 'docker.io'
}

/** Megabytes, for the local image list */
export function imageSize(bytes: number): string {
  return `${Math.max(1, Math.round(bytes / 1_000_000))} MB`
}

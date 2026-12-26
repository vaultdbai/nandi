/**
 * The AWS settings of an agent as the person types them. Mirrors
 * `AwsPolicy::normalized` (capability.rs): a role ARN, 30 to 60 session
 * minutes, region names. The backend checks again on save.
 */
import type { AwsProfileKind } from '@/lib/bindings'

export const MIN_SESSION_MINUTES = 30
export const MAX_SESSION_MINUTES = 60

export type AwsAccessMode = 'proxy' | 'keys'

/** `arn:aws[-partition]:iam::<12 digits>:role/<path and name>` */
const ROLE_ARN =
  /^arn:aws[-a-z]*:iam::\d{12}:role\/[A-Za-z0-9+=,.@_/-]*[A-Za-z0-9+=,.@_-]$/

/** `us-east-1`, `eu-central-2`, `us-gov-west-1` */
const REGION = /^[a-z]+(-[a-z]+){1,2}-\d+$/

export const isRoleArn = (arn: string): boolean => ROLE_ARN.test(arn.trim())

export const isRegion = (region: string): boolean => REGION.test(region)

export interface ParsedRegions {
  regions: string[]
  /** An `editor.errors.*` key, or null */
  error: string | null
}

/** "us-east-1, eu-west-1" (commas or spaces) as regions, lower-cased */
export function parseRegions(text: string): ParsedRegions {
  const regions: string[] = []
  for (const part of text.split(/[\s,]+/)) {
    const region = part.trim().toLowerCase()
    if (!region) continue
    if (!isRegion(region)) return { regions, error: 'editor.errors.awsRegions' }
    if (!regions.includes(region)) regions.push(region)
  }
  return { regions, error: null }
}

/** An `editor.errors.*` key when the minutes are typed but out of range */
export function minutesError(text: string): string | null {
  const typed = text.trim()
  if (!typed) return null
  const value = Number(typed)
  return Number.isInteger(value) &&
    value >= MIN_SESSION_MINUTES &&
    value <= MAX_SESSION_MINUTES
    ? null
    : 'editor.errors.awsMinutes'
}

/** An `editor.errors.*` key when a role is typed and isn't a role ARN */
export function roleError(text: string): string | null {
  const typed = text.trim()
  return typed && !isRoleArn(typed) ? 'editor.errors.awsRole' : null
}

/** Sign-ins that hand out temporary keys: scoping them needs a role */
export function givesTemporaryKeys(kind: AwsProfileKind): boolean {
  return (
    kind === 'sso' ||
    kind === 'consoleLogin' ||
    kind === 'credentialProcess' ||
    kind === 'assumeRole'
  )
}

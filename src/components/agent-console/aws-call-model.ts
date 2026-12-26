/**
 * A changing AWS call waiting for the person (`aws_sigv4_proxy`, tool
 * `aws_call`): what it calls, where, on what, with which parameters, and
 * whether anyone may be watching the run. Pure: the card renders from it.
 * Nothing is cut silently: each cut comes with how much was left out.
 */

/** The approval card's tool (`aws_sigv4_proxy::AWS_CALL_TOOL`) */
export const AWS_CALL_TOOL = 'aws_call'

export interface AwsCallRow {
  name: string
  value: string
  /** How many characters of the value the card left out */
  cutChars: number
}

export interface AwsCall {
  /** The IAM service name, e.g. `ec2` */
  service: string
  /** e.g. `TerminateInstances` */
  action: string
  region: string
  /** The first resource it names, and how many more; null when none */
  resource: string | null
  /** Every resource it names, when more than one */
  resources: string[]
  /** Resources it names beyond `resources` */
  moreResources: number
  /** One row per parameter; secret-looking values arrive hidden */
  params: AwsCallRow[]
  /** Parameter rows beyond `params` */
  moreParams: number
  /** The parameters as one line, for cards made before the rows */
  paramsText: string
  /** The whole request, secret-looking values hidden ("Show full request") */
  fullRequest: string
  /** How many characters of the whole request were left out */
  fullRequestCutChars: number
  /** The signed `x-amz-*` headers that change what the call does */
  headers: AwsCallRow[]
  /** Nobody may be watching: the run started on its own, or others run */
  unattended: boolean
  /** The agent's other current runs */
  otherRuns: string[]
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : ''
}

function count(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) && value > 0
    ? Math.floor(value)
    : 0
}

function strings(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((item): item is string => typeof item === 'string')
    : []
}

function rows(value: unknown): AwsCallRow[] {
  if (Array.isArray(value)) {
    return value.flatMap(item => {
      if (typeof item !== 'object' || item === null) return []
      const row = item as Record<string, unknown>
      return typeof row.name === 'string'
        ? [
            {
              name: row.name,
              value: text(row.value),
              cutChars: count(row.cutChars),
            },
          ]
        : []
    })
  }
  // Headers arrive as `{name: value}`
  if (typeof value === 'object' && value !== null) {
    return Object.entries(value as Record<string, unknown>).map(
      ([name, v]) => ({ name, value: text(v), cutChars: 0 })
    )
  }
  return []
}

/** The AWS call an approval is, if it is one */
export function parseAwsCall(tool: string, args: unknown): AwsCall | null {
  if (tool !== AWS_CALL_TOOL || typeof args !== 'object' || args === null) {
    return null
  }
  const card = args as Record<string, unknown>
  const service = text(card.service)
  const action = text(card.action)
  if (!service || !action) return null
  return {
    service,
    action,
    region: text(card.region),
    resource: text(card.resource) || null,
    resources: strings(card.resources),
    moreResources: count(card.moreResources),
    params: rows(card.paramRows),
    moreParams: count(card.moreParamRows),
    paramsText: text(card.params),
    fullRequest: text(card.fullRequest),
    fullRequestCutChars: count(card.fullRequestCutChars),
    headers: rows(card.headers),
    unattended: card.unattended === true,
    otherRuns: strings(card.otherRuns),
  }
}

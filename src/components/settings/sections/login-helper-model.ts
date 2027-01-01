/**
 * Settings › Cloud credentials › Login helper: what the form holds, checked
 * as Rust's domain checks it (`domain::login_helper::LoginHelper`), and what
 * the last run line says. No secrets: the helper is a program and its
 * arguments.
 */
import type {
  LoginHelper,
  LoginHelperRun,
  LoginHelperSettings,
} from '@/lib/bindings'

export const DEFAULT_TIMEOUT_SECS = 300
export const MAX_TIMEOUT_SECS = 900
export const PLACEHOLDERS = [
  'profile',
  'account',
  'role',
  'region',
  'username',
] as const

/** The values a person fills in once (`{profile}` is the profile field) */
export type ValueField = Exclude<(typeof PLACEHOLDERS)[number], 'profile'>
export const VALUE_FIELDS: ValueField[] = [
  'account',
  'role',
  'region',
  'username',
]

/** The form: blank text is "not set"; arguments are one per line */
export interface LoginHelperDraft {
  name: string
  program: string
  args: string
  profile: string
  visible: boolean
  timeoutSecs: string
  values: Record<ValueField, string>
}

export type DraftProblem =
  | 'settings.cloud.helper.problem.name'
  | 'settings.cloud.helper.problem.program'
  | 'settings.cloud.helper.problem.profile'
  | 'settings.cloud.helper.problem.timeout'
  | 'settings.cloud.helper.problem.placeholder'

export function draftFrom(helper: LoginHelper | null): LoginHelperDraft {
  return {
    name: helper?.name ?? '',
    program: helper?.program ?? '',
    args: (helper?.args ?? []).join('\n'),
    profile: helper?.profile ?? '',
    visible: helper?.visible ?? true,
    timeoutSecs: String(helper?.timeout_secs ?? DEFAULT_TIMEOUT_SECS),
    values: {
      account: helper?.values?.account ?? '',
      role: helper?.values?.role ?? '',
      region: helper?.values?.region ?? '',
      username: helper?.values?.username ?? '',
    },
  }
}

/** One argument per line; blank lines dropped, nothing else split */
export function argsFromText(text: string): string[] {
  return text
    .split(/\r?\n/)
    .map(line => line.trim())
    .filter(line => line !== '')
}

function valueOrNull(text: string): string | null {
  const trimmed = text.trim()
  return trimmed === '' ? null : trimmed
}

export function helperFrom(draft: LoginHelperDraft): LoginHelper {
  return {
    name: draft.name.trim(),
    program: draft.program.trim(),
    args: argsFromText(draft.args),
    profile: draft.profile.trim(),
    visible: draft.visible,
    timeout_secs: Number(draft.timeoutSecs),
    values: {
      account: valueOrNull(draft.values.account),
      role: valueOrNull(draft.values.role),
      region: valueOrNull(draft.values.region),
      username: valueOrNull(draft.values.username),
    },
  }
}

/** The placeholders the arguments use that have no value */
export function missingValues(draft: LoginHelperDraft): ValueField[] {
  const args = argsFromText(draft.args).join('\n')
  return VALUE_FIELDS.filter(
    field => args.includes(`{${field}}`) && draft.values[field].trim() === ''
  )
}

function isAbsolutePath(program: string): boolean {
  return /^([a-zA-Z]:[\\/]|\\\\|\/)/.test(program)
}

/** The first thing Rust would refuse, or null */
export function draftProblem(draft: LoginHelperDraft): DraftProblem | null {
  if (draft.name.trim() === '') return 'settings.cloud.helper.problem.name'
  const program = draft.program.trim()
  const bare = !/[\\/]/.test(program)
  if (
    program === '' ||
    (!bare && !isAbsolutePath(program)) ||
    /\.(bat|cmd)$/i.test(program)
  )
    return 'settings.cloud.helper.problem.program'
  if (!/^[A-Za-z0-9._\-+=@,]{1,128}$/.test(draft.profile.trim()))
    return 'settings.cloud.helper.problem.profile'
  const timeout = Number(draft.timeoutSecs)
  if (!Number.isInteger(timeout) || timeout < 1 || timeout > MAX_TIMEOUT_SECS)
    return 'settings.cloud.helper.problem.timeout'
  if (missingValues(draft).length > 0)
    return 'settings.cloud.helper.problem.placeholder'
  return null
}

/** Whether the form differs from what is saved */
export function isEdited(
  draft: LoginHelperDraft,
  saved: LoginHelper | null
): boolean {
  if (!saved) return draft.program.trim() !== '' || draft.name.trim() !== ''
  return (
    JSON.stringify(helperFrom(draft)) !==
    JSON.stringify(helperFrom(draftFrom(saved)))
  )
}

/** Renew runs what is saved, so it needs a saved, approved, unedited helper */
export function canRenew(
  settings: LoginHelperSettings,
  draft: LoginHelperDraft
): boolean {
  return (
    settings.helper !== null &&
    settings.approved &&
    !isEdited(draft, settings.helper)
  )
}

/** The last run line: which words, and what goes in them */
export interface LastRunLine {
  key:
    | 'settings.cloud.helper.lastOk'
    | 'settings.cloud.helper.lastFailed'
    | 'settings.cloud.helper.lastRefused'
  tone: 'success' | 'destructive'
  values: { account: string; arn: string; error: string }
  finishedAt: number
}

export function lastRunLine(run: LoginHelperRun | null): LastRunLine | null {
  if (!run) return null
  const values = {
    account: run.accountId ?? '',
    arn: run.arn ?? '',
    error: run.error ?? '',
  }
  switch (run.outcome) {
    case 'ok':
      return {
        key: 'settings.cloud.helper.lastOk',
        tone: 'success',
        values,
        finishedAt: run.finishedAt,
      }
    case 'failed':
      return {
        key: 'settings.cloud.helper.lastFailed',
        tone: 'destructive',
        values,
        finishedAt: run.finishedAt,
      }
    case 'refused':
      return {
        key: 'settings.cloud.helper.lastRefused',
        tone: 'destructive',
        values,
        finishedAt: run.finishedAt,
      }
  }
}

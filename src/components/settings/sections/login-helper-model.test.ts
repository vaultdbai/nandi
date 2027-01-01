import { describe, expect, it } from 'vitest'
import type { LoginHelper, LoginHelperRun } from '@/lib/bindings'
import {
  argsFromText,
  canRenew,
  draftFrom,
  draftProblem,
  helperFrom,
  isEdited,
  lastRunLine,
  missingValues,
} from './login-helper-model'

const saved: LoginHelper = {
  name: 'AWS login',
  program: 'aws',
  args: ['sso', 'login', '--profile', '{profile}'],
  profile: 'dev',
  visible: true,
  timeout_secs: 300,
  values: { account: null, role: 'developer', region: null, username: null },
}

function run(patch: Partial<LoginHelperRun>): LoginHelperRun {
  return {
    name: 'AWS login',
    hash: 'sha256:ab',
    profile: 'dev',
    startedAt: 1,
    finishedAt: 2,
    exitCode: 0,
    outcome: 'ok',
    accountId: '123456789012',
    arn: 'arn:aws:sts::123456789012:assumed-role/dev/ada',
    error: null,
    ...patch,
  }
}

describe('login helper model', () => {
  it('round-trips a saved helper through the form', () => {
    expect(helperFrom(draftFrom(saved))).toEqual(saved)
    expect(isEdited(draftFrom(saved), saved)).toBe(false)
  })

  it('takes one argument per line and never splits a line', () => {
    expect(argsFromText('sso\r\n\n  login  \n--as {role} x\n')).toEqual([
      'sso',
      'login',
      '--as {role} x',
    ])
  })

  it('starts empty with a visible window and the default timeout', () => {
    const draft = draftFrom(null)
    expect(draft.visible).toBe(true)
    expect(draft.timeoutSecs).toBe('300')
    expect(draftProblem(draft)).toBe('settings.cloud.helper.problem.name')
    expect(isEdited(draft, null)).toBe(false)
  })

  it('checks what Rust checks', () => {
    const ok = draftFrom(saved)
    expect(draftProblem(ok)).toBeNull()
    for (const program of ['', 'bin/aws', 'login.cmd', 'C:\\t\\x.BAT']) {
      expect(draftProblem({ ...ok, program })).toBe(
        'settings.cloud.helper.problem.program'
      )
    }
    expect(draftProblem({ ...ok, program: 'C:\\Tools\\login.exe' })).toBeNull()
    expect(draftProblem({ ...ok, profile: 'my profile' })).toBe(
      'settings.cloud.helper.problem.profile'
    )
    expect(draftProblem({ ...ok, timeoutSecs: '901' })).toBe(
      'settings.cloud.helper.problem.timeout'
    )
    const needsAccount = { ...ok, args: 'login\n--account={account}' }
    expect(missingValues(needsAccount)).toEqual(['account'])
    expect(draftProblem(needsAccount)).toBe(
      'settings.cloud.helper.problem.placeholder'
    )
  })

  it('renews only a saved, approved, unedited helper', () => {
    const settings = { helper: saved, approved: true, lastRun: null }
    const draft = draftFrom(saved)
    expect(canRenew(settings, draft)).toBe(true)
    expect(canRenew({ ...settings, approved: false }, draft)).toBe(false)
    expect(canRenew(settings, { ...draft, profile: 'prod' })).toBe(false)
    expect(canRenew({ ...settings, helper: null }, draft)).toBe(false)
  })

  it('says what the last run did', () => {
    expect(lastRunLine(null)).toBeNull()
    expect(lastRunLine(run({}))).toMatchObject({
      key: 'settings.cloud.helper.lastOk',
      tone: 'success',
      values: { account: '123456789012' },
    })
    expect(
      lastRunLine(run({ outcome: 'failed', error: 'exited with code 2' }))
    ).toMatchObject({
      key: 'settings.cloud.helper.lastFailed',
      tone: 'destructive',
      values: { error: 'exited with code 2' },
    })
    expect(lastRunLine(run({ outcome: 'refused' }))?.key).toBe(
      'settings.cloud.helper.lastRefused'
    )
  })
})

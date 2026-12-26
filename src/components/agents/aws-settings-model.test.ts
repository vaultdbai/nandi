import { describe, expect, it } from 'vitest'
import {
  givesTemporaryKeys,
  isRoleArn,
  minutesError,
  parseRegions,
  roleError,
} from './aws-settings-model'

describe('role ARN', () => {
  it.each([
    'arn:aws:iam::123456789012:role/nandi-agents',
    'arn:aws-us-gov:iam::123456789012:role/team/path/agents',
    ' arn:aws:iam::123456789012:role/a ',
  ])('accepts %s', arn => expect(isRoleArn(arn)).toBe(true))

  it.each([
    'nandi-agents',
    'arn:aws:iam::12345:role/x',
    'arn:aws:iam::123456789012:user/x',
    'arn:aws:iam::123456789012:role/',
    'arn:aws:iam::123456789012:role/x/',
    'arn:aws:iam::123456789012:role/has space',
    'arn:aws:s3:::bucket',
  ])('rejects %s', arn => expect(isRoleArn(arn)).toBe(false))

  it('has no error when empty', () => {
    expect(roleError('  ')).toBeNull()
    expect(roleError('nope')).toBe('editor.errors.awsRole')
  })
})

describe('session minutes', () => {
  it('allows empty and 30 to 60 whole minutes', () => {
    for (const ok of ['', ' ', '30', '45', '60'])
      expect(minutesError(ok)).toBeNull()
    for (const bad of ['29', '61', '4.5', 'abc', '-30'])
      expect(minutesError(bad)).toBe('editor.errors.awsMinutes')
  })
})

describe('regions', () => {
  it('splits on commas and spaces, lower-cases and drops repeats', () => {
    expect(parseRegions('US-East-1, eu-west-1  us-east-1')).toEqual({
      regions: ['us-east-1', 'eu-west-1'],
      error: null,
    })
    expect(parseRegions('us-gov-west-1').error).toBeNull()
    expect(parseRegions('')).toEqual({ regions: [], error: null })
  })

  it('names a bad region', () => {
    expect(parseRegions('us-east-1, mars').error).toBe(
      'editor.errors.awsRegions'
    )
    expect(parseRegions('us-east').error).toBe('editor.errors.awsRegions')
  })
})

describe('temporary keys', () => {
  it('knows which sign-ins need a role', () => {
    expect(givesTemporaryKeys('sso')).toBe(true)
    expect(givesTemporaryKeys('credentialProcess')).toBe(true)
    expect(givesTemporaryKeys('staticKeys')).toBe(false)
    expect(givesTemporaryKeys('other')).toBe(false)
  })
})

import { describe, expect, it } from 'vitest'
import {
  checkEnvRows,
  envToRows,
  MAX_ENV_VALUE_CHARS,
  MAX_ENV_VARS,
} from './agent-env-model'

const row = (name: string, value = 'x') => ({ name, value })

describe('checkEnvRows', () => {
  it('collects valid rows and ignores blank ones', () => {
    const checked = checkEnvRows([
      row('DEVELOPMENT', 'true'),
      row('', ''),
      row(' _LOG_2 ', ''),
    ])
    expect(checked.env).toEqual({ DEVELOPMENT: 'true', _LOG_2: '' })
    expect(checked.rowErrors).toEqual([null, null, null])
    expect(checked.error).toBeNull()
  })

  it('refuses secrets, pointing at the Lock box message', () => {
    for (const name of ['API_KEY', 'GITHUB_TOKEN', 'DB_PASSWORD', 'X_SECRET'])
      expect(checkEnvRows([row(name)]).rowErrors, name).toEqual([
        'agentPage.env.errors.secret',
      ])
  })

  it('refuses what Nandi owns, in any case', () => {
    for (const name of [
      'AWS_REGION',
      'ANTHROPIC_BASE_URL',
      'OPENAI_API_BASE',
      'GOOGLE_API_ENDPOINT',
      'NANDI_AGENT_ID',
      'HTTPS_PROXY',
      'http_proxy',
      'no_proxy',
      'HOME',
    ])
      expect(checkEnvRows([row(name)]).rowErrors, name).toEqual([
        'agentPage.env.errors.reserved',
      ])
  })

  it('checks names, duplicates, values and count', () => {
    expect(checkEnvRows([row('lower')]).rowErrors).toEqual([
      'agentPage.env.errors.name',
    ])
    expect(checkEnvRows([row('1A')]).rowErrors).toEqual([
      'agentPage.env.errors.name',
    ])
    expect(checkEnvRows([row('', 'v')]).rowErrors).toEqual([
      'agentPage.env.errors.nameRequired',
    ])
    expect(checkEnvRows([row('A'), row('A')]).rowErrors).toEqual([
      null,
      'agentPage.env.errors.duplicate',
    ])
    expect(
      checkEnvRows([row('A', 'x'.repeat(MAX_ENV_VALUE_CHARS + 1))]).rowErrors
    ).toEqual(['agentPage.env.errors.valueLong'])
    const many = Array.from({ length: MAX_ENV_VARS + 1 }, (_, i) =>
      row(`VAR_${i}`)
    )
    expect(checkEnvRows(many).error).toBe('agentPage.env.errors.tooMany')
    expect(checkEnvRows(many.slice(0, MAX_ENV_VARS)).error).toBeNull()
  })
})

describe('envToRows', () => {
  it('sorts by name', () => {
    expect(envToRows({ B: '2', A: '1' })).toEqual([row('A', '1'), row('B', '2')])
  })
})

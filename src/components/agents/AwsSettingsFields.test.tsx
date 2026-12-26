import { useState } from 'react'
import { describe, it, expect, beforeEach, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { act, render, screen } from '@/test/test-utils'
import { emitMockEvent } from '@/test/mock-events'
import { commands } from '@/lib/tauri-bindings'
import type { AwsProfile, CredentialStatus } from '@/lib/bindings'
import { openSettings } from '@/lib/settings-nav'
import { toDefinitionInput, type EditorDraft } from '@/hooks/useAgentEditor'
import { AwsSettingsFields, type AwsSettings } from './AwsSettingsFields'
import { AwsSignInBanner } from './AwsSignInBanner'

vi.mock('@/lib/settings-nav', () => ({ openSettings: vi.fn() }))

const ROLE = 'arn:aws:iam::123456789012:role/nandi-agents'

const profile = (name: string, kind: AwsProfile['kind']): AwsProfile => ({
  name,
  kind,
  region: null,
  ssoSession: null,
  ssoStartUrl: null,
  ssoRegion: null,
  ssoAccountId: null,
  ssoRoleName: null,
  roleArn: null,
  sourceProfile: null,
  hasStaticKeys: false,
  isDefault: false,
})

const status = (expired: boolean): CredentialStatus => ({
  source: 'sso',
  valid: !expired,
  profile: 'work',
  region: null,
  accountId: null,
  arn: null,
  expiresAt: null,
  expired,
  error: null,
  checkedAt: 0,
})

const initial: AwsSettings = {
  awsProfile: '',
  awsMode: 'proxy',
  awsRole: '',
  awsSessionMinutes: '',
  awsRegions: '',
  awsAllowChanges: false,
}

let saved: ReturnType<typeof toDefinitionInput> | null = null

/** The section as the editor hosts it: state in, the save input out */
function Host({ start = initial }: { start?: AwsSettings }) {
  const [value, setValue] = useState(start)
  return (
    <>
      <AwsSettingsFields
        value={value}
        onChange={patch => setValue(current => ({ ...current, ...patch }))}
      />
      <button
        onClick={() => {
          saved = toDefinitionInput({
            name: 'Ops',
            description: '',
            agentBody: '',
            instructions: '',
            modelProvider: '',
            modelName: '',
            image: '',
            baseImage: '',
            ports: '',
            env: [],
            memoryMb: '',
            cpu: '',
            tools: [],
            network: [],
            pilots: [],
            runtime: 'native',
            runtimeModel: '',
            ...value,
          } satisfies EditorDraft)
        }}
      >
        Save
      </button>
    </>
  )
}

describe('AwsSettingsFields', () => {
  beforeEach(() => {
    saved = null
    Object.assign(commands, {
      listAwsProfiles: vi.fn().mockResolvedValue({
        status: 'ok',
        data: [{ ...profile('work', 'sso'), isDefault: true }],
      }),
      checkAwsCredentials: vi.fn().mockResolvedValue({
        status: 'ok',
        data: status(false),
      }),
    })
  })

  it('hides the keys-only fields in proxy mode', () => {
    render(<Host />)
    expect(screen.getByLabelText('Role to assume')).toBeInTheDocument()
    expect(screen.getByLabelText('Regions')).toBeInTheDocument()
    expect(
      screen.queryByLabelText('Session length (minutes)')
    ).not.toBeInTheDocument()
    expect(screen.queryByLabelText('Allow changes')).not.toBeInTheDocument()
    expect(
      screen.getByText(/Every call goes through Nandi/)
    ).toBeInTheDocument()
  })

  it('shows them in keys mode, with a warning when changes are allowed', async () => {
    render(<Host />)
    await userEvent.click(
      screen.getByRole('radio', { name: /Short-lived keys/ })
    )
    expect(screen.getByLabelText('Session length (minutes)')).toBeVisible()
    await userEvent.click(screen.getByRole('switch', { name: 'Allow changes' }))
    expect(
      screen.getByText(/nothing asks you before the agent changes/)
    ).toBeInTheDocument()
  })

  it('saves what was typed', async () => {
    render(<Host />)
    await userEvent.click(
      screen.getByRole('radio', { name: /Short-lived keys/ })
    )
    await userEvent.type(screen.getByLabelText('Role to assume'), ROLE)
    await userEvent.type(
      screen.getByLabelText('Session length (minutes)'),
      '45'
    )
    await userEvent.type(
      screen.getByLabelText('Regions'),
      'us-east-1, eu-west-1'
    )
    await userEvent.click(screen.getByRole('switch', { name: 'Allow changes' }))
    await userEvent.click(screen.getByRole('button', { name: 'Save' }))
    expect(saved).toMatchObject({
      awsMode: 'keys',
      awsRole: ROLE,
      awsSessionMinutes: 45,
      awsRegions: ['us-east-1', 'eu-west-1'],
      awsAllowChanges: true,
    })
  })

  it('names a bad role, minutes or region', async () => {
    render(<Host start={{ ...initial, awsMode: 'keys' }} />)
    await userEvent.type(screen.getByLabelText('Role to assume'), 'nope')
    await userEvent.type(
      screen.getByLabelText('Session length (minutes)'),
      '90'
    )
    await userEvent.type(screen.getByLabelText('Regions'), 'mars')
    expect(screen.getByText(/Use a role ARN like/)).toBeInTheDocument()
    expect(screen.getByText(/A whole number from 30 to 60/)).toBeInTheDocument()
    expect(screen.getByText(/Use region names like/)).toBeInTheDocument()
  })

  it.each(['proxy', 'keys'] as const)(
    'asks for a role in %s mode when a temporary sign-in has none',
    async awsMode => {
      render(<Host start={{ ...initial, awsMode }} />)
      expect(await screen.findByRole('status')).toHaveTextContent(
        'Pick a role agents can assume'
      )
    }
  )

  it('stops asking once a role is typed', async () => {
    render(<Host />)
    await screen.findByRole('status')
    await userEvent.type(screen.getByLabelText('Role to assume'), ROLE)
    expect(screen.queryByRole('status')).not.toBeInTheDocument()
  })
})

describe('AwsSignInBanner', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    Object.assign(commands, {
      checkAwsCredentials: vi.fn().mockResolvedValue({
        status: 'ok',
        data: status(false),
      }),
    })
  })

  it('shows an expiry that happened before it mounted', async () => {
    Object.assign(commands, {
      checkAwsCredentials: vi.fn().mockResolvedValue({
        status: 'ok',
        data: status(true),
      }),
    })
    render(<AwsSignInBanner profile="work" />)
    expect(await screen.findByTestId('aws-signin-expired')).toBeInTheDocument()
  })

  it('appears when the sign-in expires and links to Cloud credentials', async () => {
    render(<AwsSignInBanner profile="work" />)
    expect(screen.queryByTestId('aws-signin-expired')).not.toBeInTheDocument()
    act(() =>
      emitMockEvent('aws://credentials_expired', {
        profile: 'work',
        error: null,
      })
    )
    expect(screen.getByTestId('aws-signin-expired')).toHaveTextContent(
      'Your AWS sign-in expired.'
    )
    await userEvent.click(screen.getByRole('button', { name: 'Log in again' }))
    expect(openSettings).toHaveBeenCalledWith('cloud')

    act(() => emitMockEvent('aws://profile_changed', {}))
    expect(screen.queryByTestId('aws-signin-expired')).not.toBeInTheDocument()
  })
})

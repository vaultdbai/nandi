import { describe, expect, it } from 'vitest'
import type { ManagedPolicyStatus, ManagedSettings } from '@/lib/bindings'
import { standingApprovalsLocked } from './managed-policy-model'

const open: ManagedSettings = {
  companion: true,
  personalNotes: true,
  visibleBrowser: true,
  phonePairing: 'allow',
  autoApprove: 'allow',
  delegationAutomations: 'allow',
  trial: true,
  publicRegistries: true,
  lockBoxPhrase: 'required',
  alwaysAllowSignin: 'allow',
}

function status(over: Partial<ManagedPolicyStatus>): ManagedPolicyStatus {
  return {
    managed: true,
    org: 'Acme',
    version: 1,
    expiresAt: null,
    detail: null,
    blocked: null,
    settings: open,
    ...over,
  }
}

describe('standingApprovalsLocked', () => {
  it('is unlocked when not managed or still loading', () => {
    expect(standingApprovalsLocked(undefined)).toBe(false)
    expect(
      standingApprovalsLocked(
        status({ managed: false, settings: { ...open, autoApprove: 'deny' } })
      )
    ).toBe(false)
  })

  it('locks under no auto mode or a blocked policy', () => {
    expect(standingApprovalsLocked(status({}))).toBe(false)
    expect(
      standingApprovalsLocked(
        status({ settings: { ...open, autoApprove: 'deny' } })
      )
    ).toBe(true)
    expect(standingApprovalsLocked(status({ blocked: 'tampered' }))).toBe(true)
  })
})

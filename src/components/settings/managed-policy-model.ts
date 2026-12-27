import type { ManagedPolicyStatus } from '@/lib/bindings'

/**
 * Whether the organization turned standing approvals off ("no auto mode"):
 * auto-approve rules and every Always allow. A blocked policy turns them
 * off too. Unknown (still loading) counts as not locked: the core refuses
 * on save anyway.
 */
export function standingApprovalsLocked(
  status: ManagedPolicyStatus | undefined
): boolean {
  if (!status?.managed) return false
  return status.blocked !== null || status.settings.autoApprove === 'deny'
}

/** Whether the organization turned standing hand-offs (delegation automations) off */
export function delegationAutomationsLocked(
  status: ManagedPolicyStatus | undefined
): boolean {
  if (!status?.managed) return false
  return (
    status.blocked !== null || status.settings.delegationAutomations === 'deny'
  )
}

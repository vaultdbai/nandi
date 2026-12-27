import {
  delegationAutomationsLocked,
  standingApprovalsLocked,
} from '@/components/settings/managed-policy-model'
import { client } from '@/lib/client'
import { useClientQuery } from '@/hooks/useClientQuery'

export const managedPolicyKeys = {
  all: ['nandi', 'managed-policy'] as const,
}

/**
 * The organization's managed policy as the core reads it: whether this
 * computer is managed and which settings it locks
 */
export function useManagedPolicy() {
  return useClientQuery(managedPolicyKeys.all, () =>
    client.getManagedPolicyStatus()
  )
}

/** Whether the organization turned standing approvals off on this computer */
export function useStandingApprovalsLocked(): boolean {
  return standingApprovalsLocked(useManagedPolicy().data)
}

/** Whether the organization turned standing hand-offs off on this computer */
export function useDelegationAutomationsLocked(): boolean {
  return delegationAutomationsLocked(useManagedPolicy().data)
}

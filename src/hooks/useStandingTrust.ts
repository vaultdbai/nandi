/**
 * Settings › Trust: every standing yes in one list, and removing one
 * through the command that owns it. Nothing is granted from there; an
 * automation is added from a to-do's "Always hand work like this".
 */
import { client } from '@/lib/client'
import type { AutoApproveRule, GrantInfo } from '@/lib/bindings'
import { useClientMutation, useClientQuery } from '@/hooks/useClientQuery'

export const standingTrustKeys = {
  all: ['standing-trust'] as const,
}

export function useStandingTrust() {
  return useClientQuery(standingTrustKeys.all, () => client.getStandingTrust())
}

/** A phone no longer does this without a yes */
export function useRemovePhoneTrust() {
  return useClientMutation(
    (input: { deviceId: string; tool: string }) =>
      client.setOwnDeviceTrust(input.deviceId, input.tool, false),
    { invalidates: standingTrustKeys.all }
  )
}

/** An agent's next fill on the site asks again */
export function useRemoveTrustedSignIn() {
  return useClientMutation(
    (input: { agentId: string; site: string }) =>
      client.removeLockBoxSignIn(input.agentId, input.site),
    { invalidates: standingTrustKeys.all }
  )
}

/** The agent's browser is refused the tracker again */
export function useRemoveTrackerGrant() {
  return useClientMutation(
    (input: { agentId: string; host: string }) =>
      client.removeTrackerGrant(input.agentId, input.host),
    { invalidates: standingTrustKeys.all }
  )
}

/** The agent loses the pilot's tools from its next step */
export function useRemovePilotGrant() {
  return useClientMutation(
    (input: { agentId: string; pilotId: string; capability: string }) =>
      client.revokePilotCapability(
        input.agentId,
        input.pilotId,
        input.capability
      ),
    { invalidates: standingTrustKeys.all }
  )
}

/** The agent's visible browser uses its own profile again */
export function useRemoveBrowserProfile() {
  return useClientMutation(
    (agentId: string) => client.setAgentBrowserProfile(agentId, null),
    { invalidates: standingTrustKeys.all }
  )
}

/** The rule list without `id`, saved the way Settings › Auto-approve does */
export function useRemoveAutoApproveRule() {
  return useClientMutation(
    (input: { rules: AutoApproveRule[]; id: string }) =>
      client.setAutoApproveRules(input.rules.filter(r => r.id !== input.id)),
    { invalidates: standingTrustKeys.all }
  )
}

/** The agent stops at its next call to the connector */
export function useRevokeTrustedAccess() {
  return useClientMutation(
    (grant: GrantInfo) => client.revokeConnectorAccess(grant),
    { invalidates: standingTrustKeys.all }
  )
}

/** The person hands work like this to that agent from now on */
export function useAddAutomation() {
  return useClientMutation(
    (input: { work: string; agentId: string }) =>
      client.addAutomation(input.work, input.agentId),
    { invalidates: standingTrustKeys.all }
  )
}

/** Work like this asks again before it is handed on */
export function useRemoveAutomation() {
  return useClientMutation((id: string) => client.removeAutomation(id), {
    invalidates: standingTrustKeys.all,
  })
}

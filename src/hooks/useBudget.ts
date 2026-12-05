/**
 * Settings › Models: the token caps runs get unless their agent.md sets its
 * own (`settings.yaml` `budget:`).
 */
import { client } from '@/lib/client'
import type { BudgetSettings } from '@/lib/bindings'
import { useClientMutation, useClientQuery } from '@/hooks/useClientQuery'

export const budgetQueryKeys = {
  all: ['budget-settings'] as const,
}

export function useBudgetSettings() {
  return useClientQuery(budgetQueryKeys.all, () => client.getBudgetSettings())
}

export function useSaveBudgetSettings() {
  return useClientMutation(
    (caps: BudgetSettings) => client.setBudgetSettings(caps),
    { invalidates: budgetQueryKeys.all }
  )
}

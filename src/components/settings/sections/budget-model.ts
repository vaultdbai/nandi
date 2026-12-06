/**
 * Settings › Models › Token limits: what the two fields hold, checked as
 * Rust's domain checks them (`domain::settings::Budget`).
 */
import type { BudgetSettings } from '@/lib/bindings'

/** The largest cap settings.yaml takes (`MAX_BUDGET_TOKENS`) */
export const MAX_BUDGET_TOKENS = 4_000_000_000

/** A field's text as a whole token count in range, else null */
export function parseCap(text: string): number | null {
  const value = Number(text.replaceAll(/[\s,_]/g, ''))
  return Number.isInteger(value) && value > 0 && value <= MAX_BUDGET_TOKENS
    ? value
    : null
}

/** Both fields as caps to save, or null while either is invalid */
export function capsFrom(run: string, tree: string): BudgetSettings | null {
  const runTokens = parseCap(run)
  const treeTokens = parseCap(tree)
  return runTokens === null || treeTokens === null
    ? null
    : { runTokens, treeTokens }
}

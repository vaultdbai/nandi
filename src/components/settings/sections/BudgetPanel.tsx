import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { useBudgetSettings, useSaveBudgetSettings } from '@/hooks/useBudget'
import type { BudgetSettings } from '@/lib/bindings'
import { capsFrom } from './budget-model'

/**
 * Settings › Models › Token limits: a run's cap and a tree's (a run and
 * its child chats). A run that reaches one waits for the person to allow
 * more or stop it. An agent's agent.md may set its own.
 */
export function BudgetPanel() {
  const { data } = useBudgetSettings()
  if (!data) return null
  return (
    <BudgetForm key={`${data.runTokens}-${data.treeTokens}`} saved={data} />
  )
}

function BudgetForm({ saved }: { saved: BudgetSettings }) {
  const { t } = useTranslation()
  const save = useSaveBudgetSettings()
  const [run, setRun] = useState(String(saved.runTokens))
  const [tree, setTree] = useState(String(saved.treeTokens))
  const caps = capsFrom(run, tree)
  const changed =
    caps !== null &&
    (caps.runTokens !== saved.runTokens || caps.treeTokens !== saved.treeTokens)

  return (
    <div className="space-y-3">
      <div className="grid gap-3 sm:grid-cols-2">
        <label className="flex flex-col gap-1 text-sm">
          {t('budget.settings.run')}
          <Input
            inputMode="numeric"
            value={run}
            onChange={event => setRun(event.target.value)}
            aria-invalid={capsFrom(run, '1') === null}
          />
          <span className="text-xs text-muted-foreground">
            {t('budget.settings.runHint')}
          </span>
        </label>
        <label className="flex flex-col gap-1 text-sm">
          {t('budget.settings.tree')}
          <Input
            inputMode="numeric"
            value={tree}
            onChange={event => setTree(event.target.value)}
            aria-invalid={capsFrom('1', tree) === null}
          />
          <span className="text-xs text-muted-foreground">
            {t('budget.settings.treeHint')}
          </span>
        </label>
      </div>
      <div className="flex justify-end">
        <Button
          size="sm"
          disabled={!changed || save.isPending}
          onClick={() => caps && save.mutate(caps)}
        >
          {t('budget.settings.save')}
        </Button>
      </div>
    </div>
  )
}

import { useTranslation } from 'react-i18next'
import { Plus, X } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { checkEnvRows, type EnvRow } from './agent-env-model'

/**
 * "Environment variables": the plain NAME/value pairs this agent's container
 * gets (`env:` in agent.md). Secrets are refused here and live in the Lock
 * box. Errors show under the row they belong to.
 */
export function AgentEnvField({
  idPrefix,
  rows,
  onChange,
  disabled = false,
}: {
  idPrefix: string
  rows: EnvRow[]
  onChange: (rows: EnvRow[]) => void
  disabled?: boolean
}) {
  const { t } = useTranslation()
  const { rowErrors, error } = checkEnvRows(rows)
  const setRow = (index: number, patch: Partial<EnvRow>) =>
    onChange(rows.map((row, i) => (i === index ? { ...row, ...patch } : row)))
  return (
    <div className="space-y-1.5">
      <Label>{t('agentPage.env.label')}</Label>
      <p className="text-xs text-muted-foreground">{t('agentPage.env.hint')}</p>
      {rows.map((row, index) => {
        const rowError = rowErrors[index]
        const id = `${idPrefix}-env-${index}`
        return (
          <div key={index} className="space-y-1">
            <div className="flex items-center gap-2">
              <Input
                id={`${id}-name`}
                dir="ltr"
                className="font-mono"
                aria-label={t('agentPage.env.name')}
                aria-invalid={rowError ? true : undefined}
                disabled={disabled}
                value={row.name}
                placeholder="DEVELOPMENT"
                onChange={event => setRow(index, { name: event.target.value })}
              />
              <Input
                id={`${id}-value`}
                dir="ltr"
                aria-label={t('agentPage.env.value')}
                aria-invalid={rowError ? true : undefined}
                disabled={disabled}
                value={row.value}
                placeholder="true"
                onChange={event => setRow(index, { value: event.target.value })}
              />
              <Button
                type="button"
                variant="ghost"
                size="icon"
                disabled={disabled}
                aria-label={t('agentPage.env.remove')}
                onClick={() => onChange(rows.filter((_, i) => i !== index))}
              >
                <X className="size-4" />
              </Button>
            </div>
            {rowError && (
              <p role="alert" className="text-xs text-destructive">
                {t(rowError)}
              </p>
            )}
          </div>
        )
      })}
      {error && (
        <p role="alert" className="text-xs text-destructive">
          {t(error)}
        </p>
      )}
      <Button
        type="button"
        variant="outline"
        size="sm"
        disabled={disabled}
        onClick={() => onChange([...rows, { name: '', value: '' }])}
      >
        <Plus className="size-4" />
        {t('agentPage.env.add')}
      </Button>
    </div>
  )
}

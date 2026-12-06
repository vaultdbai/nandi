import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Check, Gauge, Square, X } from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import {
  formatTokens,
  type BudgetWait,
} from '@/components/inbox/approval-model'
import { answerBudgetWait } from '@/lib/agent-actions'
import { cn } from '@/lib/utils'
import type { ApprovalCardData } from './ApprovalRequestCard'

interface BudgetWaitCardProps {
  message: ApprovalCardData
  wait: BudgetWait
  agentName?: string
  /** Present when the person may answer (not a read-only transcript) */
  canAnswer: boolean
  className?: string
}

/**
 * A run waiting at its token cap (`orchestrator::budget`): used of limit,
 * the cost when the model's price is known, and the person's answer:
 * allow N more tokens, or stop the run. The same card shows in chat, Run
 * Detail, the Inbox and a Request.
 */
export function BudgetWaitCard({
  message,
  wait,
  agentName,
  canAnswer,
  className,
}: BudgetWaitCardProps) {
  const { t, i18n } = useTranslation()
  const [submitting, setSubmitting] = useState(false)
  const [more, setMore] = useState(String(wait.allowTokens))
  const pending = message.status === 'pending'
  const tokens = Number(more)
  const valid = Number.isInteger(tokens) && tokens > 0
  const values = {
    used: formatTokens(wait.used, i18n.language),
    limit: formatTokens(wait.limit, i18n.language),
  }

  // The card changes when Rust's approval_resolved event arrives; until
  // then, block double submits (and re-enable if the command failed)
  const answer = async (allow: number | null) => {
    setSubmitting(true)
    if (!(await answerBudgetWait(message.id, allow))) setSubmitting(false)
  }

  return (
    <Card
      data-testid="budget-wait-card"
      className={cn(
        'gap-3 px-4 py-4 shadow-none',
        pending && 'border-warning/40 bg-warning/5',
        className
      )}
    >
      <div className="flex items-start gap-3">
        <Gauge
          aria-hidden
          className={cn(
            'mt-0.5 size-4 shrink-0',
            pending ? 'text-warning' : 'text-muted-foreground'
          )}
        />
        <div className="min-w-0 flex-1 space-y-1">
          <p className="text-xs font-medium tracking-wide text-muted-foreground uppercase">
            {agentName
              ? t('budget.labelFrom', { agent: agentName })
              : t('budget.label')}
          </p>
          <p className="text-sm font-medium break-words text-foreground">
            {t(
              wait.scope === 'tree' ? 'budget.usedTree' : 'budget.usedRun',
              values
            )}
          </p>
          {wait.costUsd !== null && wait.costUsd > 0 && (
            <p className="text-xs text-muted-foreground">
              {t('budget.cost', { cost: wait.costUsd.toFixed(2) })}
            </p>
          )}
        </div>
        {!pending && <BudgetStatus status={message.status} />}
      </div>

      {pending && canAnswer && (
        <div className="flex flex-wrap items-end justify-end gap-2">
          <label className="flex flex-col gap-1 text-xs text-muted-foreground">
            {t('budget.moreTokens')}
            <Input
              type="number"
              min={1}
              step={1000}
              inputMode="numeric"
              value={more}
              onChange={event => setMore(event.target.value)}
              className="h-8 w-36"
            />
          </label>
          <Button
            size="sm"
            variant="outline"
            disabled={submitting}
            onClick={() => void answer(null)}
          >
            <Square />
            {t('budget.stop')}
          </Button>
          <Button
            size="sm"
            disabled={submitting || !valid}
            onClick={() => void answer(tokens)}
          >
            <Check />
            {t('budget.allow', {
              tokens: valid ? formatTokens(tokens, i18n.language) : '…',
            })}
          </Button>
        </div>
      )}
    </Card>
  )
}

function BudgetStatus({ status }: { status: ApprovalCardData['status'] }) {
  const { t } = useTranslation()
  switch (status) {
    case 'approved':
      return (
        <Badge
          variant="outline"
          className="border-success/30 bg-success/10 text-success"
        >
          <Check />
          {t('budget.status.allowed')}
        </Badge>
      )
    case 'rejected':
      return (
        <Badge variant="outline" className="text-muted-foreground">
          <X />
          {t('budget.status.stopped')}
        </Badge>
      )
    default:
      return (
        <Badge variant="outline" className="text-muted-foreground">
          {t('budget.status.expired')}
        </Badge>
      )
  }
}

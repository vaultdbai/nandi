import { useTranslation } from 'react-i18next'
import { TriangleAlert } from 'lucide-react'
import type { AgentProblem } from '@/components/agents/agent-page-model'
import { cn } from '@/lib/utils'

/** One problem, as a sentence that names its fix */
export function ProblemLine({ problem }: { problem: AgentProblem }) {
  const { t } = useTranslation()
  const text =
    problem.kind === 'waiting'
      ? t('agentPage.problem.waiting', { count: problem.count })
      : t(`agentPage.problem.${problem.kind}`)
  return (
    <span
      className={cn(
        'flex items-center gap-1 truncate text-xs',
        problem.kind === 'waiting' ? 'text-warning' : 'text-destructive'
      )}
    >
      <TriangleAlert aria-hidden className="size-3 shrink-0" />
      {text}
    </span>
  )
}

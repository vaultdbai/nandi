import { useTranslation } from 'react-i18next'
import { TriangleAlert } from 'lucide-react'
import { HelpTopicView } from '@/components/help/HelpTopicView'
import { Button } from '@/components/ui/button'
import { useHelpTopics } from '@/hooks/useHelp'
import {
  useDismissProblem,
  useProblems,
  useRetryProblem,
} from '@/hooks/useProblems'
import { problemCards } from './home-model'

/**
 * What went wrong on this computer, at the top of Home: the real message,
 * the help guide's suggestion when the fix is known, Try again where the
 * step can be repeated, and Dismiss. Calm, and absent when all is well.
 * An unreachable relay is never listed here.
 */
export function ProblemsSection() {
  const { t } = useTranslation()
  const { data: problems = [] } = useProblems()
  const { data: topics = [] } = useHelpTopics()
  const dismiss = useDismissProblem()
  const retry = useRetryProblem()
  const cards = problemCards(problems)
  if (cards.length === 0) return null

  return (
    <section
      className="flex flex-col gap-3"
      aria-label={t('home.problems.title')}
      data-testid="home-problems"
    >
      <h2 className="text-sm font-medium">{t('home.problems.title')}</h2>
      {cards.map(card => {
        const topic = topics.find(topic => topic.id === card.helpTopic)
        return (
          <div
            key={card.id}
            className="flex flex-col gap-3 rounded-lg border bg-muted/40 p-4"
            data-testid={`problem-${card.id}`}
          >
            <p className="flex items-start gap-2 text-sm">
              <TriangleAlert
                aria-hidden
                className="mt-0.5 size-4 shrink-0 text-muted-foreground"
              />
              <span className="min-w-0 break-words">{card.message}</span>
            </p>
            {topic && <HelpTopicView topic={topic} />}
            <div className="flex flex-wrap gap-2">
              {card.canRetry && (
                <Button
                  size="sm"
                  disabled={retry.isPending}
                  onClick={() => retry.mutate(card.id)}
                >
                  {t('images.tryAgain')}
                </Button>
              )}
              <Button
                size="sm"
                variant="ghost"
                disabled={dismiss.isPending}
                onClick={() => dismiss.mutate(card.id)}
              >
                {t('home.problems.dismiss')}
              </Button>
            </div>
          </div>
        )
      })}
    </section>
  )
}

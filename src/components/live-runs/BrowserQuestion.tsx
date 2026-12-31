import { useTranslation } from 'react-i18next'
import { Globe } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { answerBrowserQuestion } from '@/lib/agent-actions'
import { useStopStore } from '@/store/stop-store'

/**
 * After a stop, while the agent's browser is still open: "Close the browser
 * too?" Only Close closes it. With no answer, or Keep it open, the window
 * and its sites stay (the core never closes it unasked).
 */
export function BrowserQuestion() {
  const { t } = useTranslation()
  const question = useStopStore(state => state.question)
  if (!question) return null

  return (
    <div
      role="alertdialog"
      aria-label={t('stop.browserQuestion')}
      className="flex flex-wrap items-center gap-2 border-b bg-warning/5 px-4 py-2 text-sm"
    >
      <Globe aria-hidden className="size-4 shrink-0 text-warning" />
      <span className="min-w-0 flex-1">
        {t('stop.browserQuestion')}{' '}
        <span className="text-xs text-muted-foreground">
          {t('stop.browserStays')}
        </span>
      </span>
      <Button
        size="sm"
        variant="outline"
        onClick={() => void answerBrowserQuestion(question.id, false)}
      >
        {t('stop.keepOpen')}
      </Button>
      <Button
        size="sm"
        onClick={() => void answerBrowserQuestion(question.id, true)}
      >
        {t('stop.close')}
      </Button>
    </div>
  )
}

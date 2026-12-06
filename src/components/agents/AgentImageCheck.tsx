import { useTranslation } from 'react-i18next'
import { CircleCheck, CircleX, FlaskConical, Loader2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { useCheckAgentImage } from '@/hooks/useImages'
import type { ImageFields } from './agent-image-model'

/**
 * "Build and test": gets the agent's image ready now (the download and
 * Nandi's layer, which a run would otherwise do first) and runs a quick test
 * in it with no network, so a person sees it works before an agent needs it.
 */
export function AgentImageCheck({
  agentId,
  value,
  disabled = false,
}: {
  agentId: string
  value: ImageFields
  disabled?: boolean
}) {
  const { t } = useTranslation()
  const check = useCheckAgentImage(agentId)
  const result = check.data

  return (
    <div className="space-y-2">
      <Button
        type="button"
        size="sm"
        variant="outline"
        disabled={disabled || check.isPending}
        onClick={() => check.mutate(value)}
      >
        {check.isPending ? (
          <Loader2 className="animate-spin" />
        ) : (
          <FlaskConical />
        )}
        {check.isPending
          ? t('agentPage.image.check.running')
          : t('agentPage.image.check.button')}
      </Button>
      <p className="text-xs text-muted-foreground">
        {t('agentPage.image.check.hint')}
      </p>
      {check.isError && (
        <p role="alert" className="text-xs text-destructive" dir="auto">
          {check.error.message}
        </p>
      )}
      {result && !check.isPending && (
        <div className="space-y-1" role="status">
          <p
            className={`flex items-center gap-1 text-sm ${result.passed ? '' : 'text-destructive'}`}
          >
            {result.passed ? (
              <CircleCheck className="size-4 text-success" />
            ) : (
              <CircleX className="size-4" />
            )}
            {result.passed
              ? t('agentPage.image.check.passed', { image: result.image })
              : t('agentPage.image.check.failed', { image: result.image })}
          </p>
          {result.output && (
            <pre
              dir="ltr"
              className="max-h-48 overflow-auto rounded-md bg-muted p-2 text-xs whitespace-pre-wrap"
            >
              {result.output}
            </pre>
          )}
        </div>
      )}
    </div>
  )
}

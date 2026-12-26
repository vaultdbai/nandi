import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from '@/components/ui/collapsible'
import { usePilotInstallOutput } from '@/hooks/usePilots'

/**
 * What a pilot's install printed (`pilot://install_output`), folded under
 * its Install button while it installs and after it fails. Mount it for
 * one install (change `key` to start a fresh log). Nothing until a line
 * arrives.
 */
export function PilotInstallLog({ pilotId }: { pilotId: string }) {
  const { t } = useTranslation()
  const lines = usePilotInstallOutput(pilotId)
  if (lines.length === 0) return null
  return (
    <Collapsible className="w-full">
      <CollapsibleTrigger asChild>
        <Button variant="link" size="sm" className="h-auto p-0 text-xs">
          {t('pilots.log.toggle')}
        </Button>
      </CollapsibleTrigger>
      <CollapsibleContent>
        <pre
          aria-label={t('pilots.log.label')}
          className="mt-1 max-h-40 overflow-auto rounded-md bg-muted p-2 text-xs whitespace-pre-wrap"
        >
          {lines.join('\n')}
        </pre>
      </CollapsibleContent>
    </Collapsible>
  )
}

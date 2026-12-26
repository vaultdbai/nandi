import { useTranslation } from 'react-i18next'
import { CircleCheck, Download, TriangleAlert } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Spinner } from '@/components/ui/spinner'
import { useInstallHarness, useToolsStatus } from '@/hooks/useImages'
import type { ToolBundle } from '@/lib/bindings'
import { cn } from '@/lib/utils'
import { JobLog } from './JobLog'
import {
  bundleForHarness,
  installState,
  installUnsupported,
} from './harness-install-model'

/**
 * Install / Update on a runtime card: fetches the harness's tools into the
 * sandbox ahead of its first run (the same install first use does, through
 * the company registries when set). Test then runs inside the container.
 */
export function HarnessInstall({ harnessId }: { harnessId: string }) {
  const { t } = useTranslation()
  const bundle = bundleForHarness(harnessId)
  if (bundle) return <BundleInstall harnessId={harnessId} bundle={bundle} />
  if (installUnsupported(harnessId))
    return (
      <p
        className="text-xs text-muted-foreground"
        data-testid="harness-install-unsupported"
      >
        {t('harness.card.installUnsupported')}
      </p>
    )
  return null
}

function BundleInstall({
  harnessId,
  bundle,
}: {
  harnessId: string
  bundle: ToolBundle
}) {
  const { t } = useTranslation()
  const { data: status } = useToolsStatus(bundle)
  const install = useInstallHarness(harnessId, bundle)
  const state = installState(status, install.isPending)
  const installing = state === 'installing'

  return (
    <div className="flex flex-col gap-1.5" data-testid="harness-install">
      <div className="flex flex-wrap items-center gap-2">
        <Button
          size="sm"
          variant="outline"
          disabled={!status || installing || !status.dockerRunning}
          onClick={() =>
            install.mutate(undefined, {
              onError: error => toast.error(error.message),
            })
          }
        >
          {installing ? <Spinner /> : <Download />}
          {installing
            ? t('harness.card.installing')
            : state === 'installed'
              ? t('harness.card.update')
              : t('harness.card.install')}
        </Button>
        <p
          data-testid="harness-install-state"
          className={cn(
            'flex items-center gap-1.5 text-xs',
            state === 'failed' ? 'text-warning' : 'text-muted-foreground'
          )}
        >
          {state === 'installed' ? (
            <>
              <CircleCheck className="size-3.5 text-success" />
              {t('harness.card.installedInSandbox')}
            </>
          ) : state === 'failed' ? (
            <>
              <TriangleAlert className="size-3.5" />
              {t('harness.card.installFailed', { error: status?.error })}
            </>
          ) : state === 'idle' ? (
            t('harness.card.installHint')
          ) : null}
        </p>
      </div>
      {status && <JobLog log={status.log} open={installing} />}
    </div>
  )
}

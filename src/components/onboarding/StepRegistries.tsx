import { useTranslation } from 'react-i18next'
import { RegistriesForm } from '@/components/registries/RegistriesForm'
import { anyRegistrySet } from '@/components/settings/sections/package-registries-model'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import {
  useHostRegistries,
  usePackageRegistries,
} from '@/hooks/usePackageRegistries'

export interface StepRegistriesProps {
  onNext: () => void
  onBack: () => void
}

/**
 * Onboarding: the company's own Docker, pip and npm registries. Optional:
 * most people skip it. What this computer already uses (addresses only) fills
 * the empty fields; the Lock box entry stays the person's choice.
 */
export function StepRegistries({ onNext, onBack }: StepRegistriesProps) {
  const { t } = useTranslation()
  const saved = usePackageRegistries()
  const host = useHostRegistries()
  const ready = saved.data !== undefined && !host.isPending
  return (
    <div className="flex flex-col gap-6">
      <div className="space-y-1">
        <h2 className="text-lg font-semibold">
          {t('onboarding.registries.title')}
        </h2>
        <p className="text-sm text-muted-foreground">
          {t('onboarding.registries.description')}
        </p>
      </div>
      {saved.error && (
        <p className="text-sm text-destructive">{saved.error.message}</p>
      )}
      {!ready && !saved.error && <Skeleton className="h-40 w-full" />}
      {ready && (
        <RegistriesForm
          key={JSON.stringify(saved.data)}
          saved={saved.data}
          prefill
        />
      )}
      <div className="flex items-center justify-between gap-2">
        <Button variant="ghost" onClick={onBack}>
          {t('onboarding.back')}
        </Button>
        {saved.data && anyRegistrySet(saved.data) ? (
          <Button onClick={onNext}>{t('onboarding.continue')}</Button>
        ) : (
          <Button variant="secondary" onClick={onNext}>
            {t('onboarding.registries.skip')}
          </Button>
        )}
      </div>
    </div>
  )
}

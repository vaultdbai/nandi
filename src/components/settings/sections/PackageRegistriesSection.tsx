import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { RegistriesForm } from '@/components/registries/RegistriesForm'
import { Skeleton } from '@/components/ui/skeleton'
import {
  useHostRegistries,
  useMoveToLockBox,
  usePackageRegistries,
} from '@/hooks/usePackageRegistries'
import type { HostRegistriesFound, RegistryKind } from '@/lib/bindings'
import { SettingsGroup, SettingsSectionFrame } from '../SettingsFrame'

/**
 * Settings › Package registries: where images, pip and npm packages come
 * from. pip and npm go through Nandi's proxy, which adds the picked Lock
 * box entry; containers never hold it. Docker uses this computer's own
 * `docker login`.
 */
export function PackageRegistriesSection() {
  const { t } = useTranslation()
  const { data, error } = usePackageRegistries()
  return (
    <SettingsSectionFrame
      title={t('settings.section.packages')}
      description={t('registries.description')}
    >
      {error && <p className="text-sm text-destructive">{error.message}</p>}
      {!data && !error && <Skeleton className="h-40 w-full" />}
      {data && <HostRegistriesNote />}
      {data && <RegistriesForm key={JSON.stringify(data)} saved={data} />}
    </SettingsSectionFrame>
  )
}

/** What this computer's own npm, pip and uv config names, and where from */
function HostRegistriesNote() {
  const { data } = useHostRegistries()
  if (!data || (data.registries.length === 0 && !data.companyCa)) return null
  return <HostRegistriesList found={data} />
}

function HostRegistriesList({ found }: { found: HostRegistriesFound }) {
  const { t } = useTranslation()
  const move = useMoveToLockBox()
  const moveToLockBox = (kind: RegistryKind) =>
    move.mutate(kind, {
      onSuccess: moved =>
        toast.success(t('registries.host.moved', { entry: moved.entry })),
      onError: e =>
        toast.error(t('registries.host.moveFailed'), {
          description: e.message,
        }),
    })
  return (
    <SettingsGroup
      title={t('registries.host.title')}
      description={t('registries.host.note')}
    >
      <ul className="flex flex-col gap-1 text-sm">
        {found.registries.map(registry => (
          <li key={registry.kind}>
            {t('registries.host.line', {
              kind: registry.kind,
              url: registry.url,
              source: registry.source,
            })}
            {registry.credential === 'used' && (
              <span className="text-xs text-muted-foreground">
                {' '}
                {t('registries.host.token')}
              </span>
            )}
            {!registry.inEffect && (
              <span className="text-xs text-muted-foreground">
                {' '}
                {t('registries.host.overridden')}
              </span>
            )}
            {registry.credential === 'used' && registry.inEffect && (
              <span className="ms-2 inline-flex items-center gap-2">
                <Button
                  variant="outline"
                  size="sm"
                  disabled={move.isPending}
                  title={t('registries.host.moveHint')}
                  onClick={() => moveToLockBox(registry.kind as RegistryKind)}
                >
                  {move.isPending && move.variables === registry.kind
                    ? t('registries.host.moving')
                    : t('registries.host.moveToLockBox')}
                </Button>
              </span>
            )}
          </li>
        ))}
      </ul>
      {found.companyCa && (
        <p className="text-xs text-muted-foreground">
          {t('registries.host.ca', {
            path: found.companyCa.path,
            source: found.companyCa.source,
          })}
          {found.companyCa.problem && (
            <span className="text-destructive"> {found.companyCa.problem}</span>
          )}
        </p>
      )}
      {found.npmScopes.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t('registries.host.scopes', { scopes: found.npmScopes.join(', ') })}
        </p>
      )}
      {found.notes.map(note => (
        <p key={note} className="text-xs text-muted-foreground">
          {note}
        </p>
      ))}
    </SettingsGroup>
  )
}

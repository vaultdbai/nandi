import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { NativeSelect, NativeSelectOption } from '@/components/ui/native-select'
import { Skeleton } from '@/components/ui/skeleton'
import { useLockBox } from '@/hooks/useLockBox'
import {
  useHostRegistries,
  useMoveToLockBox,
  usePackageRegistries,
  useSavePackageRegistries,
  useTestRegistry,
} from '@/hooks/usePackageRegistries'
import type {
  HostRegistriesFound,
  PackageRegistries,
  RegistryKind,
  RegistryTest,
} from '@/lib/bindings'
import { openSettings } from '@/lib/settings-nav'
import { SettingsGroup, SettingsSectionFrame } from '../SettingsFrame'
import {
  canTest,
  changed,
  draftFrom,
  entryChoices,
  problems,
  registriesFrom,
  type DraftProblem,
  type RegistriesDraft,
} from './package-registries-model'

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

function RegistriesForm({ saved }: { saved: PackageRegistries }) {
  const { t } = useTranslation()
  const save = useSavePackageRegistries()
  const { data: lockBox } = useLockBox()
  const choices = entryChoices(lockBox?.entries ?? [])
  const [draft, setDraft] = useState<RegistriesDraft>(() => draftFrom(saved))
  const found = problems(draft)
  const ready = registriesFrom(draft)
  const set = (patch: Partial<RegistriesDraft>) =>
    setDraft(current => ({ ...current, ...patch }))

  const test = useTestRegistry()
  const [results, setResults] = useState<
    Partial<Record<RegistryKind, RegistryTest>>
  >({})
  const runTest = (kind: RegistryKind) =>
    test.mutate(kind, {
      onSuccess: result =>
        setResults(current => ({ ...current, [kind]: result })),
      onError: e =>
        setResults(current => ({
          ...current,
          [kind]: { ok: false, message: e.message },
        })),
    })
  const tester = (kind: RegistryKind) => ({
    canTest: canTest(kind, draft, saved),
    testing: test.isPending && test.variables === kind,
    result: results[kind] ?? null,
    onTest: () => runTest(kind),
  })

  const submit = () => {
    if (!ready) return
    save.mutate(ready, {
      onSuccess: () => toast.success(t('registries.saved')),
      onError: e =>
        toast.error(t('registries.saveFailed'), { description: e.message }),
    })
  }

  return (
    <div className="flex flex-col gap-6">
      <SettingsGroup
        title={t('registries.docker.title')}
        description={t('registries.docker.note')}
      >
        <label className="flex flex-col gap-1 text-sm">
          {t('registries.docker.host')}
          <Input
            value={draft.docker}
            placeholder="registry.example.com"
            onChange={event => set({ docker: event.target.value })}
            aria-invalid={found.docker !== null}
          />
          {found.docker && (
            <span className="text-xs text-destructive">{t(found.docker)}</span>
          )}
        </label>
        <TestRow {...tester('docker')} />
      </SettingsGroup>

      <UpstreamGroup
        title={t('registries.pip.title')}
        urlLabel={t('registries.pip.url')}
        placeholder="https://artifactory.example.com/api/pypi/pypi/simple"
        url={draft.pipUrl}
        entry={draft.pipEntry}
        problem={found.pip}
        choices={choices}
        onUrl={pipUrl => set({ pipUrl })}
        onEntry={pipEntry => set({ pipEntry })}
        {...tester('pip')}
      />
      <UpstreamGroup
        title={t('registries.npm.title')}
        urlLabel={t('registries.npm.url')}
        placeholder="https://artifactory.example.com/api/npm/npm/"
        url={draft.npmUrl}
        entry={draft.npmEntry}
        problem={found.npm}
        choices={choices}
        onUrl={npmUrl => set({ npmUrl })}
        onEntry={npmEntry => set({ npmEntry })}
        {...tester('npm')}
      />

      <SettingsGroup
        title={t('registries.ca.title')}
        description={t('registries.ca.note')}
      >
        <label className="flex flex-col gap-1 text-sm">
          {t('registries.ca.file')}
          <Input
            value={draft.caFile}
            placeholder="/etc/ssl/company-ca.pem"
            onChange={event => set({ caFile: event.target.value })}
          />
        </label>
      </SettingsGroup>

      <p className="text-xs text-muted-foreground">
        {t('registries.httpsNote')}{' '}
        <Button
          variant="link"
          size="sm"
          className="h-auto p-0 text-xs"
          onClick={() => openSettings('lockBox')}
        >
          {t('registries.openLockBox')}
        </Button>
      </p>
      <p className="text-xs text-muted-foreground">
        {t('registries.agentsNote')}
      </p>
      <div className="flex justify-end">
        <Button
          size="sm"
          disabled={!ready || !changed(draft, saved) || save.isPending}
          onClick={submit}
        >
          {t('registries.save')}
        </Button>
      </div>
    </div>
  )
}

function UpstreamGroup({
  title,
  urlLabel,
  placeholder,
  url,
  entry,
  problem,
  choices,
  onUrl,
  onEntry,
  canTest,
  testing,
  result,
  onTest,
}: {
  title: string
  urlLabel: string
  placeholder: string
  url: string
  entry: string
  problem: DraftProblem | null
  choices: { name: string; forRegistries: boolean }[]
  onUrl: (url: string) => void
  onEntry: (entry: string) => void
} & TestRowProps) {
  const { t } = useTranslation()
  const listed = choices.some(choice => choice.name === entry)
  return (
    <SettingsGroup title={title}>
      <div className="grid gap-3 sm:grid-cols-2">
        <label className="flex flex-col gap-1 text-sm">
          {urlLabel}
          <Input
            value={url}
            placeholder={placeholder}
            onChange={event => onUrl(event.target.value)}
            aria-invalid={problem === 'registries.problem.httpsOnly'}
          />
        </label>
        <label className="flex flex-col gap-1 text-sm">
          {t('registries.entry')}
          <NativeSelect
            value={entry}
            onChange={event => onEntry(event.target.value)}
          >
            <NativeSelectOption value="">
              {t('registries.noEntry')}
            </NativeSelectOption>
            {!listed && entry && (
              <NativeSelectOption value={entry}>{entry}</NativeSelectOption>
            )}
            {choices.map(choice => (
              <NativeSelectOption key={choice.name} value={choice.name}>
                {choice.forRegistries
                  ? choice.name
                  : t('registries.entryNotAllowed', { name: choice.name })}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </label>
      </div>
      {problem && <p className="text-xs text-destructive">{t(problem)}</p>}
      <TestRow
        canTest={canTest}
        testing={testing}
        result={result}
        onTest={onTest}
      />
    </SettingsGroup>
  )
}

interface TestRowProps {
  canTest: boolean
  testing: boolean
  result: RegistryTest | null
  onTest: () => void
}

/** The Test button and what the last test said */
function TestRow({ canTest, testing, result, onTest }: TestRowProps) {
  const { t } = useTranslation()
  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center gap-2">
        <Button
          variant="outline"
          size="sm"
          disabled={!canTest || testing}
          onClick={onTest}
        >
          {testing ? t('registries.testing') : t('registries.test')}
        </Button>
        {!canTest && (
          <span className="text-xs text-muted-foreground">
            {t('registries.testNeedsSave')}
          </span>
        )}
      </div>
      {result && (
        <p
          role="status"
          className={
            result.ok
              ? 'text-xs text-muted-foreground'
              : 'text-xs text-destructive'
          }
        >
          {result.message}
        </p>
      )}
    </div>
  )
}

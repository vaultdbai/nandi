import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { NativeSelect, NativeSelectOption } from '@/components/ui/native-select'
import { SettingsGroup } from '@/components/settings/SettingsFrame'
import {
  canTest,
  changed,
  draftFrom,
  entryChoices,
  detectedUrl,
  fillFromDetected,
  hasDetected,
  problems,
  registriesFrom,
  type DraftProblem,
  type RegistriesDraft,
} from '@/components/settings/sections/package-registries-model'
import { useLockBox } from '@/hooks/useLockBox'
import {
  useHostRegistries,
  useSavePackageRegistries,
  useTestRegistry,
} from '@/hooks/usePackageRegistries'
import type {
  PackageRegistries,
  RegistryKind,
  RegistryTest,
} from '@/lib/bindings'
import { openSettings } from '@/lib/settings-nav'

/**
 * The package registries editor: Settings › Package registries and the setup
 * step share it. Docker, pip and npm each take an address, pip and npm a Lock
 * box entry, and each has a Test button that tests what is saved.
 * What this computer already uses (`get_host_registries`) prefills only the
 * fields that are empty and shows where each address was found.
 */
export function RegistriesForm({
  saved,
  prefill = false,
  onSaved,
  onDraft,
}: {
  saved: PackageRegistries
  /** Start with the empty fields filled from this computer (setup does) */
  prefill?: boolean
  onSaved?: () => void
  /**
   * Told what the form holds as it changes: the registries to save (`null`
   * while the form has a problem) and whether the person edited anything
   * (the prefill alone is not an edit)
   */
  onDraft?: (state: {
    registries: PackageRegistries | null
    edited: boolean
  }) => void
}) {
  const { t } = useTranslation()
  const save = useSavePackageRegistries()
  const { data: lockBox } = useLockBox()
  const choices = entryChoices(lockBox?.entries ?? [])
  const host = useHostRegistries()
  const detected = host.data ?? null
  const [draft, setDraft] = useState<RegistriesDraft>(() =>
    prefill && detected
      ? fillFromDetected(draftFrom(saved), detected)
      : draftFrom(saved)
  )
  const fillFromComputer = () => {
    if (!detected || !hasDetected(detected)) {
      toast.info(t('registries.detect.none'))
      return
    }
    setDraft(current => fillFromDetected(current, detected))
  }
  const found = problems(draft)
  const ready = registriesFrom(draft)
  const [initial] = useState(() => JSON.stringify(draft))
  const edited = JSON.stringify(draft) !== initial
  useEffect(() => {
    onDraft?.({ registries: registriesFrom(draft), edited })
  }, [draft, edited, onDraft])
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
      onSuccess: () => {
        toast.success(t('registries.saved'))
        onSaved?.()
      },
      onError: e =>
        toast.error(t('registries.saveFailed'), { description: e.message }),
    })
  }

  return (
    <div className="flex flex-col gap-6">
      <div className="flex justify-end">
        <Button variant="outline" size="sm" onClick={fillFromComputer}>
          {t('registries.detect.fill')}
        </Button>
      </div>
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
          {detected && detected.dockerHosts.length > 0 && (
            <span className="text-xs text-muted-foreground">
              {t('registries.detect.docker', {
                hosts: detected.dockerHosts.join(', '),
              })}
            </span>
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
        hint={detected ? detectedUrl(detected, 'pip') : null}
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
        hint={detected ? detectedUrl(detected, 'npm') : null}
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
  hint,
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
  hint: { url: string; source: string } | null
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
      {hint && (
        <p className="text-xs text-muted-foreground">
          {t('registries.detect.found', hint)}
        </p>
      )}
      <p className="text-xs text-muted-foreground">
        {t('registries.entryHint')}
      </p>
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

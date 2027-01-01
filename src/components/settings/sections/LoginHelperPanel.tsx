import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { RefreshCw } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Skeleton } from '@/components/ui/skeleton'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import {
  useLoginHelper,
  useRenewLoginHelper,
  useSaveLoginHelper,
} from '@/hooks/useAwsAuth'
import { formatRelativeTime } from '@/lib/format-time'
import type { LoginHelperSettings } from '@/lib/bindings'
import { cn } from '@/lib/utils'
import {
  canRenew,
  draftFrom,
  draftProblem,
  helperFrom,
  isEdited,
  lastRunLine,
  MAX_TIMEOUT_SECS,
  VALUE_FIELDS,
  type LoginHelperDraft,
} from './login-helper-model'

/**
 * Settings › Cloud credentials › Login helper: the company's own program
 * that renews an AWS profile. Saving approves it; Renew runs it on this
 * computer and then checks the profile with AWS.
 */
export function LoginHelperPanel() {
  const { t } = useTranslation()
  const { data, error } = useLoginHelper()

  return (
    <div
      className="flex flex-col gap-3 rounded-lg border p-4"
      data-settings-focus="aws-login-helper"
    >
      <h4 className="text-sm font-medium">
        {t('settings.cloud.helper.title')}
      </h4>
      <p className="text-sm text-muted-foreground">
        {t('settings.cloud.helper.hint')}
      </p>
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {t('settings.cloud.loadFailed')}
        </p>
      )}
      {data ? (
        <LoginHelperForm
          key={data.helper ? JSON.stringify(data.helper) : 'none'}
          settings={data}
        />
      ) : (
        !error && <Skeleton className="h-40" />
      )}
    </div>
  )
}

function LoginHelperForm({ settings }: { settings: LoginHelperSettings }) {
  const { t, i18n } = useTranslation()
  const [draft, setDraft] = useState<LoginHelperDraft>(() =>
    draftFrom(settings.helper)
  )
  const save = useSaveLoginHelper()
  const renew = useRenewLoginHelper()
  const problem = draftProblem(draft)
  const edited = isEdited(draft, settings.helper)
  const last = lastRunLine(settings.lastRun)
  const busy = save.isPending || renew.isPending

  const set = (patch: Partial<LoginHelperDraft>) =>
    setDraft(current => ({ ...current, ...patch }))

  const onSave = () =>
    save.mutate(helperFrom(draft), {
      onSuccess: () => toast.success(t('settings.cloud.helper.saved')),
      onError: e =>
        toast.error(t('settings.cloud.saveFailed', { error: e.message })),
    })

  const onRemove = () =>
    save.mutate(null, {
      onSuccess: () => toast.success(t('settings.cloud.helper.removed')),
      onError: e =>
        toast.error(t('settings.cloud.saveFailed', { error: e.message })),
    })

  const onRenew = () =>
    renew.mutate(undefined, {
      onError: e =>
        toast.error(t('settings.cloud.saveFailed', { error: e.message })),
    })

  return (
    <form
      className="flex flex-col gap-3"
      onSubmit={event => {
        event.preventDefault()
        if (!problem && edited) onSave()
      }}
    >
      <Field id="helper-name" label={t('settings.cloud.helper.name')}>
        <Input
          id="helper-name"
          value={draft.name}
          onChange={e => set({ name: e.target.value })}
          placeholder={t('settings.cloud.helper.namePlaceholder')}
        />
      </Field>
      <Field
        id="helper-program"
        label={t('settings.cloud.helper.program')}
        hint={t('settings.cloud.helper.programHint')}
      >
        <Input
          id="helper-program"
          dir="ltr"
          autoComplete="off"
          spellCheck={false}
          value={draft.program}
          onChange={e => set({ program: e.target.value })}
          placeholder="aws"
        />
      </Field>
      <Field
        id="helper-args"
        label={t('settings.cloud.helper.args')}
        hint={t('settings.cloud.helper.argsHint')}
      >
        <Textarea
          id="helper-args"
          dir="ltr"
          rows={4}
          spellCheck={false}
          className="font-mono"
          value={draft.args}
          onChange={e => set({ args: e.target.value })}
          placeholder={'sso\nlogin\n--profile\n{profile}'}
        />
      </Field>
      <Field id="helper-profile" label={t('settings.cloud.helper.profile')}>
        <Input
          id="helper-profile"
          dir="ltr"
          autoComplete="off"
          spellCheck={false}
          value={draft.profile}
          onChange={e => set({ profile: e.target.value })}
          placeholder="dev"
        />
      </Field>
      <p className="text-sm text-muted-foreground">
        {t('settings.cloud.helper.valuesHint')}
      </p>
      <div className="grid gap-3 sm:grid-cols-2">
        {VALUE_FIELDS.map(field => (
          <Field
            key={field}
            id={`helper-${field}`}
            label={t(`settings.cloud.helper.value.${field}`)}
          >
            <Input
              id={`helper-${field}`}
              dir="ltr"
              autoComplete="off"
              spellCheck={false}
              value={draft.values[field]}
              onChange={e =>
                set({ values: { ...draft.values, [field]: e.target.value } })
              }
            />
          </Field>
        ))}
      </div>
      <div className="flex flex-wrap items-center gap-4">
        <div className="flex items-center gap-2">
          <Switch
            id="helper-visible"
            checked={draft.visible}
            onCheckedChange={visible => set({ visible })}
          />
          <Label htmlFor="helper-visible">
            {t('settings.cloud.helper.visible')}
          </Label>
        </div>
        <div className="flex items-center gap-2">
          <Label htmlFor="helper-timeout">
            {t('settings.cloud.helper.timeout')}
          </Label>
          <Input
            id="helper-timeout"
            type="number"
            min={1}
            max={MAX_TIMEOUT_SECS}
            className="w-24"
            value={draft.timeoutSecs}
            onChange={e => set({ timeoutSecs: e.target.value })}
          />
        </div>
      </div>

      {problem && edited && (
        <p role="alert" className="text-sm text-destructive">
          {t(problem)}
        </p>
      )}
      {settings.helper && !settings.approved && !edited && (
        <p role="alert" className="text-sm text-destructive">
          {t('settings.cloud.helper.notApproved')}
        </p>
      )}

      <div className="flex flex-wrap gap-2">
        <Button
          type="submit"
          size="sm"
          disabled={busy || !!problem || (!edited && settings.approved)}
        >
          {t('settings.cloud.helper.save')}
        </Button>
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={busy || !canRenew(settings, draft)}
          onClick={onRenew}
        >
          {renew.isPending ? <Spinner /> : <RefreshCw />}
          {t(
            renew.isPending
              ? 'settings.cloud.helper.renewing'
              : 'settings.cloud.helper.renew'
          )}
        </Button>
        {settings.helper && (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={busy}
            onClick={onRemove}
          >
            {t('settings.cloud.helper.remove')}
          </Button>
        )}
      </div>

      <p
        className={cn(
          'text-sm',
          last?.tone === 'success' && 'text-success',
          last?.tone === 'destructive' && 'text-destructive',
          !last && 'text-muted-foreground'
        )}
        aria-live="polite"
      >
        {last
          ? t(last.key, {
              ...last.values,
              when: formatRelativeTime(last.finishedAt, i18n.language),
            })
          : t('settings.cloud.helper.never')}
      </p>
    </form>
  )
}

function Field({
  id,
  label,
  hint,
  children,
}: {
  id: string
  label: string
  hint?: string
  children: React.ReactNode
}) {
  return (
    <div className="flex flex-col gap-1.5">
      <Label htmlFor={id}>{label}</Label>
      {children}
      {hint && <p className="text-xs text-muted-foreground">{hint}</p>}
    </div>
  )
}

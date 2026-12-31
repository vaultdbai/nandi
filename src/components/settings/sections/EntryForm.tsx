import { useTranslation } from 'react-i18next'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect, NativeSelectOption } from '@/components/ui/native-select'
import { Textarea } from '@/components/ui/textarea'
import type { EntryKind, LockLevel } from '@/lib/bindings'
import {
  ENTRY_KINDS,
  fieldLabelKey,
  HEADER_PRESETS,
  isMultiline,
  LOCK_LEVELS,
  lockKey,
  shows,
  siteOf,
  UNLOCK_MINUTES,
  type EntryDraft,
  type FieldId,
  type HeaderPreset,
} from './lock-box-model'

/**
 * The fields of one Lock box entry, KeePass-like: which ones show depends on
 * its kind (`fieldsOf`). A secret is typed here once; when editing, a blank
 * secret means "keep what is saved". The kind can be picked only while
 * adding.
 */
export function EntryForm({
  draft,
  adding,
  agents,
  onChange,
}: {
  draft: EntryDraft
  adding: boolean
  agents: { id: string; name: string }[]
  onChange: (patch: Partial<EntryDraft>) => void
}) {
  const { t } = useTranslation()
  const { kind } = draft
  const show = (field: FieldId) => shows(kind, field, draft.basic)
  const label = (field: FieldId) => t(fieldLabelKey(field, kind))
  const text = (
    field: 'title' | 'name' | 'username' | 'url',
    options: { placeholder?: string; hint?: string } = {}
  ) => (
    <div className="flex flex-col gap-1.5">
      <Label htmlFor={`entry-${field}`}>{label(field)}</Label>
      <Input
        id={`entry-${field}`}
        value={draft[field]}
        placeholder={options.placeholder}
        autoComplete="off"
        spellCheck={false}
        onChange={event =>
          onChange({ [field]: event.target.value } as Partial<EntryDraft>)
        }
      />
      {options.hint && (
        <p className="text-xs text-muted-foreground">{options.hint}</p>
      )}
    </div>
  )
  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-1.5">
        <Label htmlFor="entry-kind">{t('lockBox.kindLabel')}</Label>
        <NativeSelect
          id="entry-kind"
          value={kind}
          disabled={!adding}
          onChange={event =>
            onChange({ kind: event.target.value as EntryKind })
          }
        >
          {ENTRY_KINDS.map(option => (
            <NativeSelectOption key={option} value={option}>
              {t(`lockBox.kind.${option}`)}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </div>
      {show('title') && text('title')}
      {show('name') && kind !== 'login' && text('name')}
      {show('username') && text('username')}
      {show('value') && (
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="entry-value">{label('value')}</Label>
          {isMultiline(kind) ? (
            <Textarea
              id="entry-value"
              value={draft.value}
              rows={kind === 'sshKey' ? 6 : 4}
              autoComplete="off"
              spellCheck={false}
              onChange={event => onChange({ value: event.target.value })}
            />
          ) : (
            <Input
              id="entry-value"
              type="password"
              value={draft.value}
              autoComplete="new-password"
              spellCheck={false}
              onChange={event => onChange({ value: event.target.value })}
            />
          )}
          {!adding && (
            <p className="text-xs text-muted-foreground">
              {t('lockBox.valueEditHint')}
            </p>
          )}
        </div>
      )}
      {show('url') && text('url')}
      {kind === 'login' && (
        <div className="flex flex-col gap-2">
          <label className="flex items-center gap-2 text-sm">
            <Checkbox
              checked={draft.basic}
              onCheckedChange={next => onChange({ basic: next === true })}
            />
            {t('lockBox.basic.toggle')}
          </label>
          {draft.basic && (
            <>
              <p className="text-xs text-muted-foreground">
                {t('lockBox.basic.hint')}
              </p>
              {text('name', {
                placeholder: siteOf(draft.url),
                hint: t('lockBox.basic.nameHint'),
              })}
            </>
          )}
        </div>
      )}
      {show('sites') && (
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="entry-sites">{label('sites')}</Label>
          <Textarea
            id="entry-sites"
            value={draft.hosts}
            rows={2}
            placeholder="api.github.com"
            spellCheck={false}
            onChange={event => onChange({ hosts: event.target.value })}
          />
          <p className="text-xs text-muted-foreground">
            {t('lockBox.sitesHint')}
          </p>
        </div>
      )}
      {show('agents') && (
        <fieldset className="flex flex-col gap-2">
          <legend className="mb-1 text-sm font-medium">
            {label('agents')}
          </legend>
          {agents.map(agent => (
            <label key={agent.id} className="flex items-center gap-2 text-sm">
              <Checkbox
                checked={draft.agents.includes(agent.id)}
                onCheckedChange={next =>
                  onChange({
                    agents:
                      next === true
                        ? [...draft.agents, agent.id]
                        : draft.agents.filter(id => id !== agent.id),
                  })
                }
              />
              {agent.name}
            </label>
          ))}
        </fieldset>
      )}
      {show('lock') && (
        <>
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="entry-lock">{label('lock')}</Label>
            <NativeSelect
              id="entry-lock"
              value={draft.lock}
              onChange={event =>
                onChange({ lock: event.target.value as LockLevel })
              }
            >
              {LOCK_LEVELS.map(level => (
                <NativeSelectOption key={level} value={level}>
                  {t(lockKey(level))}
                </NativeSelectOption>
              ))}
            </NativeSelect>
            <p className="text-xs text-muted-foreground">
              {t(`lockBox.lockHint.${draft.lock}`)}
            </p>
          </div>
          {draft.lock === 'locked' && (
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="entry-minutes">{t('lockBox.unlockFor')}</Label>
              <NativeSelect
                id="entry-minutes"
                value={String(draft.unlockMinutes)}
                onChange={event =>
                  onChange({ unlockMinutes: Number(event.target.value) })
                }
              >
                {UNLOCK_MINUTES.map(minutes => (
                  <NativeSelectOption key={minutes} value={String(minutes)}>
                    {t('lockBox.minutes', { count: minutes })}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </div>
          )}
        </>
      )}
      {show('header') && (
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="entry-header">{label('header')}</Label>
          <NativeSelect
            id="entry-header"
            value={draft.header}
            onChange={event =>
              onChange({ header: event.target.value as HeaderPreset })
            }
          >
            {HEADER_PRESETS.map(preset => (
              <NativeSelectOption key={preset} value={preset}>
                {t(`lockBox.header.${preset}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
          {draft.header === 'custom' && (
            <div className="flex gap-2">
              <Input
                aria-label={t('lockBox.headerName')}
                placeholder={t('lockBox.headerName')}
                value={draft.customHeader}
                onChange={event =>
                  onChange({ customHeader: event.target.value })
                }
              />
              <Input
                aria-label={t('lockBox.headerPrefix')}
                placeholder={t('lockBox.headerPrefix')}
                value={draft.customPrefix}
                onChange={event =>
                  onChange({ customPrefix: event.target.value })
                }
              />
            </div>
          )}
        </div>
      )}
      {show('notes') && (
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="entry-notes">{label('notes')}</Label>
          <Textarea
            id="entry-notes"
            value={draft.notes}
            rows={3}
            autoComplete="off"
            spellCheck={false}
            onChange={event => onChange({ notes: event.target.value })}
          />
          {!adding && (
            <p className="text-xs text-muted-foreground">
              {t('lockBox.valueEditHint')}
            </p>
          )}
        </div>
      )}
    </div>
  )
}

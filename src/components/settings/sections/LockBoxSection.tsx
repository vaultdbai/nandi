import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  Eye,
  KeyRound,
  Lock,
  LockOpen,
  Pencil,
  Plus,
  StickyNote,
  TerminalSquare,
  Ticket,
  Trash2,
  UserRound,
} from 'lucide-react'
import { toast } from 'sonner'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Label } from '@/components/ui/label'
import { NativeSelect, NativeSelectOption } from '@/components/ui/native-select'
import { Skeleton } from '@/components/ui/skeleton'
import { Spinner } from '@/components/ui/spinner'
import { useAgents } from '@/hooks/useAgents'
import {
  useAddEntry,
  useDeleteEntry,
  useLockBox,
  useLockKey,
  useRevealEntry,
  useUnlockKey,
  useUpdateEntry,
} from '@/hooks/useLockBox'
import type { EntryKind, EntryView, RevealedEntry } from '@/lib/bindings'
import { SettingsSectionFrame } from '../SettingsFrame'
import { EntryForm } from './EntryForm'
import { LockBoxPasswords } from './LockBoxPasswords'
import { LockBoxVault } from './LockBoxVault'
import { REGISTRIES_AGENT } from './package-registries-model'
import {
  changeOf,
  draftOf,
  draftProblem,
  emptyDraft,
  entryLabel,
  entryWarning,
  filterEntries,
  isAgentEntry,
  KIND_FILTERS,
  lockKey,
  newEntryOf,
  type EntryDraft,
  type KindFilter,
} from './lock-box-model'

/** Commands reject with the core's error string, not an `Error` */
function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

const KIND_ICONS: Record<EntryKind, typeof KeyRound> = {
  login: UserRound,
  apiKey: KeyRound,
  token: Ticket,
  sshKey: TerminalSquare,
  note: StickyNote,
}

/**
 * Settings › Lock box: logins, API keys, tokens, SSH keys and notes in one
 * list, with a filter by kind. The box has its own password: until it is set
 * up and unlocked, nothing is added or released. Each entry is listed by
 * what it is called, its kind and where it is used; never its value, which
 * is sealed into the system keychain when it is added. Only the person can
 * show a value again, with the box unlocked.
 */
export function LockBoxSection() {
  const { t } = useTranslation()
  const lockBox = useLockBox()
  const [editing, setEditing] = useState<EntryView | 'new' | null>(null)
  const [filter, setFilter] = useState<KindFilter>('all')
  const unlocked = lockBox.data?.vault.unlockedUntil != null
  const entries = lockBox.data?.entries ?? []
  const shown = filterEntries(entries, filter)
  return (
    <SettingsSectionFrame
      title={t('settings.section.lockBox')}
      description={t('lockBox.description')}
      actions={
        <Button
          size="sm"
          disabled={!unlocked}
          onClick={() => setEditing('new')}
        >
          <Plus />
          {t('lockBox.add')}
        </Button>
      }
    >
      <p className="text-sm text-muted-foreground">
        {t('lockBox.whatAgentsSee')}
      </p>
      {lockBox.isPending && <Skeleton className="h-32 w-full" />}
      {lockBox.isError && (
        <Alert variant="destructive">
          <AlertDescription>{t('lockBox.loadFailed')}</AlertDescription>
        </Alert>
      )}
      {lockBox.isSuccess && <LockBoxVault vault={lockBox.data.vault} />}
      {lockBox.isSuccess && lockBox.data.systemUnlock === null && (
        <Alert>
          <AlertDescription>{t('lockBox.noSystemUnlock')}</AlertDescription>
        </Alert>
      )}
      {lockBox.isSuccess && entries.length === 0 && (
        <p className="text-sm text-muted-foreground">{t('lockBox.none')}</p>
      )}
      {entries.length > 0 && (
        <div className="flex items-center gap-2">
          <Label htmlFor="lock-box-filter">{t('lockBox.filter.label')}</Label>
          <NativeSelect
            id="lock-box-filter"
            value={filter}
            onChange={event => setFilter(event.target.value as KindFilter)}
          >
            {KIND_FILTERS.map(option => (
              <NativeSelectOption key={option} value={option}>
                {option === 'all'
                  ? t('lockBox.filter.all')
                  : t(`lockBox.kind.${option}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </div>
      )}
      {entries.length > 0 && shown.length === 0 && (
        <p className="text-sm text-muted-foreground">{t('lockBox.noMatch')}</p>
      )}
      {shown.map(entry => (
        <EntryCard
          key={entry.id}
          entry={entry}
          unlocked={unlocked}
          systemUnlock={lockBox.data?.systemUnlock ?? null}
          onEdit={() => setEditing(entry)}
        />
      ))}
      {lockBox.isSuccess && (
        <LockBoxPasswords signIns={lockBox.data.signIns} unlocked={unlocked} />
      )}
      {editing !== null && (
        <EntryDialog
          entry={editing === 'new' ? null : editing}
          onClose={() => setEditing(null)}
        />
      )}
    </SettingsSectionFrame>
  )
}

function EntryCard({
  entry,
  unlocked,
  systemUnlock,
  onEdit,
}: {
  entry: EntryView
  unlocked: boolean
  systemUnlock: string | null
  onEdit: () => void
}) {
  const { t } = useTranslation()
  const { data: agents = [] } = useAgents()
  const unlock = useUnlockKey()
  const lock = useLockKey()
  const reveal = useRevealEntry()
  const [revealed, setRevealed] = useState<RevealedEntry | null>(null)
  const { reset: resetReveal } = reveal
  const closeReveal = () => {
    setRevealed(null)
    resetReveal()
  }
  // The box locked: no plain value stays on screen or in the mutation
  const [wasUnlocked, setWasUnlocked] = useState(unlocked)
  if (wasUnlocked !== unlocked) {
    setWasUnlocked(unlocked)
    if (!unlocked) setRevealed(null)
  }
  useEffect(() => {
    if (!unlocked) resetReveal()
  }, [unlocked, resetReveal])
  const nameOf = (id: string) =>
    id === REGISTRIES_AGENT
      ? t('registries.agentName')
      : (agents.find(a => a.id === id)?.name ?? id)
  const label = entryLabel(entry)
  const warning = entryWarning(entry)
  const rules = entry.rules
  const keyKind = isAgentEntry(entry)
  const locked = keyKind && rules.lock === 'locked' && entry.name !== null
  const Icon = KIND_ICONS[entry.kind]
  return (
    <section
      className="flex flex-col gap-2 rounded-lg border p-4"
      aria-label={label}
    >
      <div className="flex flex-wrap items-start gap-3">
        <Icon className="mt-0.5 size-5 shrink-0 text-muted-foreground" />
        <div className="min-w-0 flex-1">
          <h3 className="text-sm font-semibold break-all">{label}</h3>
          <div className="mt-1 flex flex-wrap gap-1.5">
            <Badge variant="secondary">{t(`lockBox.kind.${entry.kind}`)}</Badge>
            {keyKind && (
              <Badge variant="outline">{t(lockKey(rules.lock))}</Badge>
            )}
            {entry.hasNotes && (
              <Badge variant="outline">{t('lockBox.hasNotes')}</Badge>
            )}
          </div>
          {entry.kind === 'login' && (
            <p className="mt-1 text-sm text-muted-foreground">
              {entry.username ?? t('lockBox.passwords.usernameHidden')}
              {entry.rules.hosts[0] && ` · ${entry.rules.hosts[0]}`}
            </p>
          )}
        </div>
        {locked &&
          entry.name !== null &&
          systemUnlock !== null &&
          (entry.unlockedUntil === null ? (
            <Button
              size="sm"
              variant="outline"
              disabled={unlock.isPending}
              onClick={() =>
                unlock.mutate(entry.name ?? '', {
                  onError: error =>
                    toast.error(t('lockBox.unlockFailed'), {
                      description: errorText(error),
                    }),
                })
              }
            >
              {unlock.isPending ? <Spinner /> : <LockOpen />}
              {t('lockBox.unlock', { prompt: systemUnlock })}
            </Button>
          ) : (
            <Button
              size="sm"
              variant="outline"
              disabled={lock.isPending}
              onClick={() => lock.mutate(entry.name ?? '')}
            >
              <Lock />
              {t('lockBox.lockNow')}
            </Button>
          ))}
        <Button
          size="sm"
          variant="outline"
          aria-label={t('lockBox.reveal', { name: label })}
          disabled={!unlocked || reveal.isPending}
          onClick={() =>
            reveal.mutate(entry.id, {
              onSuccess: setRevealed,
              onError: error =>
                toast.error(t('lockBox.revealFailed'), {
                  description: errorText(error),
                }),
            })
          }
        >
          {reveal.isPending ? <Spinner /> : <Eye />}
        </Button>
        <Button
          size="sm"
          variant="outline"
          aria-label={t('lockBox.edit', { name: label })}
          onClick={onEdit}
        >
          <Pencil />
        </Button>
        <DeleteButton entry={entry} label={label} />
      </div>
      {keyKind && (
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
          <dt className="text-muted-foreground">{t('lockBox.sites')}</dt>
          <dd className="font-mono text-xs break-all">
            {rules.hosts.length > 0
              ? rules.hosts.join(', ')
              : t('lockBox.noneSet')}
          </dd>
          <dt className="text-muted-foreground">{t('lockBox.agents')}</dt>
          <dd>
            {rules.agents.length > 0
              ? rules.agents.map(nameOf).join(', ')
              : t('lockBox.noneSet')}
          </dd>
          <dt className="text-muted-foreground">{t('lockBox.lastUse')}</dt>
          <dd>
            {entry.lastUsedAt === null
              ? t('lockBox.neverUsed')
              : t('lockBox.lastUseBy', {
                  when: new Date(entry.lastUsedAt).toLocaleString(),
                  agent: nameOf(entry.lastUsedBy ?? ''),
                  host: entry.lastUsedHost ?? '',
                })}
          </dd>
          {entry.unlockedUntil !== null && (
            <>
              <dt className="text-muted-foreground">{t('lockBox.unlocked')}</dt>
              <dd>
                {t('lockBox.unlockedUntil', {
                  when: new Date(entry.unlockedUntil).toLocaleTimeString(),
                })}
              </dd>
            </>
          )}
        </dl>
      )}
      {warning && <p className="text-xs text-warning">{t(warning)}</p>}
      {revealed && (
        <RevealDialog label={label} revealed={revealed} onClose={closeReveal} />
      )}
    </section>
  )
}

/** A value shown to the person; gone when the window closes */
function RevealDialog({
  label,
  revealed,
  onClose,
}: {
  label: string
  revealed: RevealedEntry
  onClose: () => void
}) {
  const { t } = useTranslation()
  return (
    <Dialog open onOpenChange={open => !open && onClose()}>
      <DialogContent
        showCloseButton={false}
        className="max-h-[90vh] overflow-y-auto"
      >
        <DialogHeader>
          <DialogTitle>{t('lockBox.revealTitle', { name: label })}</DialogTitle>
          <DialogDescription>
            {t('lockBox.revealDescription')}
          </DialogDescription>
        </DialogHeader>
        <pre
          aria-label={t('lockBox.revealTitle', { name: label })}
          className="rounded-md bg-muted p-3 font-mono text-xs break-all whitespace-pre-wrap"
        >
          {revealed.value}
        </pre>
        {revealed.notes && (
          <div className="flex flex-col gap-1">
            <p className="text-sm font-medium">{t('lockBox.field.notes')}</p>
            <pre className="rounded-md bg-muted p-3 font-mono text-xs break-all whitespace-pre-wrap">
              {revealed.notes}
            </pre>
          </div>
        )}
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {t('lockBox.close')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

function DeleteButton({ entry, label }: { entry: EntryView; label: string }) {
  const { t } = useTranslation()
  const remove = useDeleteEntry()
  const [confirming, setConfirming] = useState(false)
  return (
    <>
      <Button
        size="sm"
        variant="outline"
        aria-label={t('lockBox.delete', { name: label })}
        disabled={remove.isPending}
        onClick={() => setConfirming(true)}
      >
        <Trash2 />
      </Button>
      <AlertDialog open={confirming} onOpenChange={setConfirming}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {t('lockBox.deleteTitle', { name: label })}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {t('lockBox.deleteDescription')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('lockBox.cancel')}</AlertDialogCancel>
            <AlertDialogAction
              onClick={() =>
                remove.mutate(entry.id, {
                  onSuccess: () =>
                    toast.success(t('lockBox.deleted', { name: label })),
                  onError: error =>
                    toast.error(t('lockBox.deleteFailed'), {
                      description: errorText(error),
                    }),
                })
              }
            >
              {t('lockBox.deleteConfirm')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}

/** Add an entry (its secrets typed once), or change a saved one */
function EntryDialog({
  entry,
  onClose,
}: {
  entry: EntryView | null
  onClose: () => void
}) {
  const { t } = useTranslation()
  const { data: agents = [] } = useAgents()
  const add = useAddEntry()
  const update = useUpdateEntry()
  const [draft, setDraft] = useState<EntryDraft>(() =>
    entry ? draftOf(entry) : emptyDraft()
  )
  const adding = entry === null
  const problem = draftProblem(draft, adding)
  const pending = add.isPending || update.isPending
  const label = entry ? entryLabel(entry) : ''

  const save = () => {
    const done = {
      onSuccess: () => {
        toast.success(
          t('lockBox.saved', { name: label || draft.name || draft.title })
        )
        onClose()
      },
      onError: (error: unknown) =>
        toast.error(t('lockBox.saveFailed'), { description: errorText(error) }),
    }
    if (entry === null) {
      add.mutate(newEntryOf(draft), done)
    } else {
      update.mutate(changeOf(entry.id, draft), done)
    }
  }

  return (
    <Dialog open onOpenChange={open => !open && onClose()}>
      <DialogContent className="max-h-[90vh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>
            {adding
              ? t('lockBox.addTitle')
              : t('lockBox.editTitle', { name: label })}
          </DialogTitle>
          <DialogDescription>{t('lockBox.formDescription')}</DialogDescription>
        </DialogHeader>
        <EntryForm
          draft={draft}
          adding={adding}
          agents={[
            ...agents,
            // Not an agent: the proxy's package registries
            { id: REGISTRIES_AGENT, name: t('registries.agentName') },
          ]}
          onChange={patch => setDraft(current => ({ ...current, ...patch }))}
        />
        {problem && hasTyped(draft) && (
          <p className="text-xs text-destructive">{t(problem)}</p>
        )}
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {t('lockBox.cancel')}
          </Button>
          <Button disabled={problem !== null || pending} onClick={save}>
            {pending && <Spinner />}
            {adding ? t('lockBox.addConfirm') : t('lockBox.save')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

/** Whether the person typed anything yet: no complaint about a fresh form */
function hasTyped(draft: EntryDraft): boolean {
  return [draft.name, draft.title, draft.username, draft.value, draft.url].some(
    text => text.trim() !== ''
  )
}

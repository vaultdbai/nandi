import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FileUp, Trash2 } from 'lucide-react'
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
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Spinner } from '@/components/ui/spinner'
import {
  useDeleteImportedFile,
  useDeletePassword,
  useImportPasswords,
  usePreviewImport,
  useRemoveSignIn,
} from '@/hooks/useLockBox'
import { useAgents } from '@/hooks/useAgents'
import type {
  ImportDone,
  ImportPreview,
  PasswordView,
  SignInView,
} from '@/lib/bindings'
import { isDesktop } from '@/lib/client'
import { skipReasonKey } from './lock-box-model'

/** Commands reject with the core's error string, not an `Error` */
function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

/** A native picker for one `.csv` file; `null` when cancelled */
async function pickCsv(): Promise<string | null> {
  const { open } = await import('@tauri-apps/plugin-dialog')
  const chosen = await open({
    directory: false,
    multiple: false,
    filters: [{ name: 'CSV', extensions: ['csv'] }],
  })
  return typeof chosen === 'string' ? chosen : null
}

/**
 * The Lock box's passwords: site and username (only while the box is
 * unlocked), never the password. Import reads a browser's or password
 * manager's CSV export on this computer, then offers to delete the file.
 * Desktop only: the browser can't pick a file on this computer.
 */
export function LockBoxPasswords({
  passwords,
  signIns,
  unlocked,
}: {
  passwords: PasswordView[]
  signIns: SignInView[]
  unlocked: boolean
}) {
  const { t } = useTranslation()
  const preview = usePreviewImport()
  const [picked, setPicked] = useState<{
    path: string
    preview: ImportPreview
  } | null>(null)
  const [imported, setImported] = useState<ImportDone | null>(null)

  const choose = async () => {
    const path = await pickCsv()
    if (!path) return
    preview.mutate(path, {
      onSuccess: result => setPicked({ path, preview: result }),
      onError: error =>
        toast.error(t('lockBox.passwords.readFailed'), {
          description: errorText(error),
        }),
    })
  }

  return (
    <section
      className="flex flex-col gap-3"
      aria-label={t('lockBox.passwords.title')}
    >
      <div className="flex flex-wrap items-center gap-2">
        <h3 className="flex-1 text-sm font-semibold">
          {t('lockBox.passwords.title')}
        </h3>
        {isDesktop() && (
          <Button
            size="sm"
            variant="outline"
            disabled={!unlocked || preview.isPending}
            onClick={() => void choose()}
          >
            {preview.isPending ? <Spinner /> : <FileUp />}
            {t('lockBox.passwords.import')}
          </Button>
        )}
      </div>
      <p className="text-sm text-muted-foreground">
        {t('lockBox.passwords.description')}
      </p>
      {passwords.length === 0 ? (
        <p className="text-sm text-muted-foreground">
          {t('lockBox.passwords.none')}
        </p>
      ) : (
        <ul className="flex flex-col divide-y rounded-lg border">
          {passwords.map(password => (
            <PasswordRow key={password.id} password={password} />
          ))}
        </ul>
      )}
      {signIns.length > 0 && <SignIns signIns={signIns} />}
      {picked && (
        <ImportDialog
          path={picked.path}
          preview={picked.preview}
          onClose={() => setPicked(null)}
          onImported={done => {
            setPicked(null)
            setImported(done)
          }}
        />
      )}
      {imported && (
        <DeleteFileDialog done={imported} onClose={() => setImported(null)} />
      )}
    </section>
  )
}

/** "Always allow <agent> to sign in to <site>", each removable */
function SignIns({ signIns }: { signIns: SignInView[] }) {
  const { t } = useTranslation()
  const { data: agents = [] } = useAgents()
  const remove = useRemoveSignIn()
  const nameOf = (id: string) => agents.find(a => a.id === id)?.name ?? id
  return (
    <div className="flex flex-col gap-2">
      <h4 className="text-sm font-medium">{t('lockBox.signIns.title')}</h4>
      <ul className="flex flex-col divide-y rounded-lg border">
        {signIns.map(grant => (
          <li
            key={`${grant.agentId} ${grant.site}`}
            className="flex items-center gap-3 px-3 py-2 text-sm"
          >
            <span className="min-w-0 flex-1">
              {t('lockBox.signIns.always', {
                agent: nameOf(grant.agentId),
                site: grant.site,
              })}
            </span>
            <Button
              size="sm"
              variant="outline"
              disabled={remove.isPending}
              onClick={() =>
                remove.mutate(
                  { agentId: grant.agentId, site: grant.site },
                  {
                    onError: error =>
                      toast.error(t('lockBox.deleteFailed'), {
                        description: errorText(error),
                      }),
                  }
                )
              }
            >
              {t('lockBox.signIns.remove')}
            </Button>
          </li>
        ))}
      </ul>
    </div>
  )
}

function PasswordRow({ password }: { password: PasswordView }) {
  const { t } = useTranslation()
  const remove = useDeletePassword()
  const [confirming, setConfirming] = useState(false)
  return (
    <li className="flex items-center gap-3 px-3 py-2 text-sm">
      <div className="min-w-0 flex-1">
        <p className="font-mono text-xs break-all">{password.site}</p>
        <p className="text-muted-foreground">
          {password.username ?? t('lockBox.passwords.usernameHidden')}
          {password.title && ` · ${password.title}`}
        </p>
      </div>
      <Button
        size="sm"
        variant="outline"
        aria-label={t('lockBox.passwords.delete', { site: password.site })}
        disabled={remove.isPending}
        onClick={() => setConfirming(true)}
      >
        <Trash2 />
      </Button>
      <AlertDialog open={confirming} onOpenChange={setConfirming}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {t('lockBox.passwords.deleteTitle', { site: password.site })}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {t('lockBox.passwords.deleteDescription')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('lockBox.cancel')}</AlertDialogCancel>
            <AlertDialogAction
              onClick={() =>
                remove.mutate(password.id, {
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
    </li>
  )
}

/** What the file holds, before anything is kept */
function ImportDialog({
  path,
  preview,
  onClose,
  onImported,
}: {
  path: string
  preview: ImportPreview
  onClose: () => void
  onImported: (done: ImportDone) => void
}) {
  const { t } = useTranslation()
  const importing = useImportPasswords()
  const saved = preview.rows.filter(row => row.saved).length
  const [updateSaved, setUpdateSaved] = useState(false)
  const submit = () =>
    importing.mutate(
      { path, updateSaved },
      {
        onSuccess: onImported,
        onError: error =>
          toast.error(t('lockBox.passwords.importFailed'), {
            description: errorText(error),
          }),
      }
    )
  return (
    <Dialog open onOpenChange={open => !open && onClose()}>
      <DialogContent className="max-h-[90vh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>{t('lockBox.passwords.previewTitle')}</DialogTitle>
          <DialogDescription>
            {t('lockBox.passwords.previewDescription', {
              count: preview.rows.length,
            })}
          </DialogDescription>
        </DialogHeader>
        <ul className="flex max-h-64 flex-col gap-1 overflow-y-auto text-sm">
          {preview.rows.map(row => (
            <li key={row.line} className="flex items-center gap-2">
              <span className="font-mono text-xs break-all">{row.site}</span>
              <span className="text-muted-foreground">{row.username}</span>
              {row.saved && (
                <Badge variant="secondary">
                  {t('lockBox.passwords.saved')}
                </Badge>
              )}
            </li>
          ))}
        </ul>
        {preview.skipped.length > 0 && (
          <div className="flex flex-col gap-1 text-sm">
            <p className="font-medium">
              {t('lockBox.passwords.skipped', {
                count: preview.skipped.length,
              })}
            </p>
            <ul className="max-h-32 overflow-y-auto text-xs text-muted-foreground">
              {preview.skipped.map(skip => (
                <li key={skip.line}>
                  {t('lockBox.passwords.skippedLine', {
                    line: skip.line,
                    reason: t(skipReasonKey(skip.reason)),
                  })}
                </li>
              ))}
            </ul>
          </div>
        )}
        {saved > 0 && (
          <label className="flex items-center gap-2 text-sm">
            <Checkbox
              checked={updateSaved}
              onCheckedChange={next => setUpdateSaved(next === true)}
            />
            {t('lockBox.passwords.updateSaved', { count: saved })}
          </label>
        )}
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {t('lockBox.cancel')}
          </Button>
          <Button
            disabled={preview.rows.length === 0 || importing.isPending}
            onClick={submit}
          >
            {importing.isPending && <Spinner />}
            {t('lockBox.passwords.importConfirm')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

/** After an import: the file still holds every password in plain text */
function DeleteFileDialog({
  done,
  onClose,
}: {
  done: ImportDone
  onClose: () => void
}) {
  const { t } = useTranslation()
  const remove = useDeleteImportedFile()
  return (
    <AlertDialog open onOpenChange={open => !open && onClose()}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            {t('lockBox.passwords.importedTitle')}
          </AlertDialogTitle>
          <AlertDialogDescription>
            {t('lockBox.passwords.imported', {
              added: done.added,
              updated: done.updated,
              kept: done.kept,
              skipped: done.skipped,
            })}{' '}
            {t('lockBox.passwords.deleteFileAsk')}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>
            {t('lockBox.passwords.keepFile')}
          </AlertDialogCancel>
          <AlertDialogAction
            onClick={() =>
              remove.mutate(undefined, {
                onSuccess: () =>
                  toast.success(t('lockBox.passwords.fileDeleted')),
                onError: error =>
                  toast.error(t('lockBox.passwords.fileDeleteFailed'), {
                    description: errorText(error),
                  }),
              })
            }
          >
            {t('lockBox.passwords.deleteFile')}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}

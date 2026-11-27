import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { KeySquare, Lock, LockOpen } from 'lucide-react'
import { toast } from 'sonner'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect, NativeSelectOption } from '@/components/ui/native-select'
import { Spinner } from '@/components/ui/spinner'
import { Textarea } from '@/components/ui/textarea'
import { useNow } from '@/components/agents/task-utils'
import {
  useFinishSetup,
  useLockBoxNow,
  useRecoverBox,
  useResetBox,
  useSetUnlockMinutes,
  useStartSetup,
  useUnlockBox,
} from '@/hooks/useLockBox'
import type { SetupPhrase, VaultStatus } from '@/lib/bindings'
import {
  minutesLeft,
  passwordProblem,
  RESET_CONFIRM,
  secondStepKey,
  unlockChoices,
} from './lock-box-model'

/** Commands reject with the core's error string, not an `Error` */
function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

/**
 * The box's own lock: set its password up, unlock it for a time, lock it
 * now. Until it is set up and unlocked, no key is released or added. The
 * password and the recovery phrase are typed here and go to the core; the
 * view keeps neither once its dialog closes.
 */
export function LockBoxVault({ vault }: { vault: VaultStatus }) {
  if (!vault.setUp) return <NotSetUp />
  if (vault.unlockedUntil === null) return <Locked vault={vault} />
  return <Unlocked until={vault.unlockedUntil} minutes={vault.unlockMinutes} />
}

function NotSetUp() {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  return (
    <Alert>
      <KeySquare />
      <AlertTitle>{t('lockBox.vault.setUpTitle')}</AlertTitle>
      <AlertDescription className="flex flex-col items-start gap-2">
        <p>{t('lockBox.vault.setUpDescription')}</p>
        <Button size="sm" onClick={() => setOpen(true)}>
          {t('lockBox.vault.setUp')}
        </Button>
      </AlertDescription>
      {open && <SetupDialog onClose={() => setOpen(false)} />}
    </Alert>
  )
}

/** The two password fields and their rule, shared by set-up and recovery */
function NewPassword({
  password,
  again,
  onPassword,
  onAgain,
}: {
  password: string
  again: string
  onPassword: (value: string) => void
  onAgain: (value: string) => void
}) {
  const { t } = useTranslation()
  const problem = passwordProblem(password, again)
  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-col gap-1.5">
        <Label htmlFor="lock-box-password">{t('lockBox.vault.password')}</Label>
        <Input
          id="lock-box-password"
          type="password"
          value={password}
          autoComplete="new-password"
          onChange={event => onPassword(event.target.value)}
        />
        <p className="text-xs text-muted-foreground">
          {t('lockBox.vault.passwordRule')}
        </p>
      </div>
      <div className="flex flex-col gap-1.5">
        <Label htmlFor="lock-box-password-again">
          {t('lockBox.vault.passwordAgain')}
        </Label>
        <Input
          id="lock-box-password-again"
          type="password"
          value={again}
          autoComplete="new-password"
          onChange={event => onAgain(event.target.value)}
        />
      </div>
      {problem && password !== '' && again !== '' && (
        <p className="text-xs text-destructive">{t(problem)}</p>
      )}
    </div>
  )
}

/** Password twice, then the phrase shown once, then 3 of its words back */
function SetupDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const start = useStartSetup()
  const finish = useFinishSetup()
  const [password, setPassword] = useState('')
  const [again, setAgain] = useState('')
  const [phrase, setPhrase] = useState<SetupPhrase | null>(null)
  const [checking, setChecking] = useState(false)
  const [words, setWords] = useState<string[]>(['', '', ''])

  const next = () =>
    start.mutate(password, {
      onSuccess: made => {
        setPhrase(made)
        setPassword('')
        setAgain('')
      },
      onError: error =>
        toast.error(t('lockBox.vault.setUpFailed'), {
          description: errorText(error),
        }),
    })

  const done = () =>
    finish.mutate(words, {
      onSuccess: () => {
        toast.success(t('lockBox.vault.setUpDone'))
        onClose()
      },
      onError: error =>
        toast.error(t('lockBox.vault.wordsWrong'), {
          description: errorText(error),
        }),
    })

  return (
    <Dialog open onOpenChange={open => !open && onClose()}>
      <DialogContent className="max-h-[90vh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>{t('lockBox.vault.setUpTitle')}</DialogTitle>
          <DialogDescription>
            {phrase === null
              ? t('lockBox.vault.setUpDescription')
              : checking
                ? t('lockBox.vault.checkDescription')
                : t('lockBox.vault.phraseDescription')}
          </DialogDescription>
        </DialogHeader>
        {phrase === null && (
          <div className="flex flex-col gap-3">
            <NewPassword
              password={password}
              again={again}
              onPassword={setPassword}
              onAgain={setAgain}
            />
            <p className="text-xs text-muted-foreground">
              {t('lockBox.vault.limits')}
            </p>
          </div>
        )}
        {phrase !== null && !checking && (
          <ol
            className="grid grid-cols-3 gap-x-4 gap-y-1 font-mono text-sm"
            aria-label={t('lockBox.vault.phrase')}
          >
            {phrase.words.map((word, index) => (
              <li key={index} className="flex gap-2">
                <span className="w-6 text-end text-muted-foreground">
                  {index + 1}.
                </span>
                <span>{word}</span>
              </li>
            ))}
          </ol>
        )}
        {phrase !== null && checking && (
          <div className="flex flex-col gap-3">
            {phrase.ask.map((place, index) => (
              <div key={place} className="flex flex-col gap-1.5">
                <Label htmlFor={`lock-box-word-${place}`}>
                  {t('lockBox.vault.word', { place })}
                </Label>
                <Input
                  id={`lock-box-word-${place}`}
                  value={words[index] ?? ''}
                  autoComplete="off"
                  spellCheck={false}
                  onChange={event =>
                    setWords(
                      words.map((word, i) =>
                        i === index ? event.target.value : word
                      )
                    )
                  }
                />
              </div>
            ))}
          </div>
        )}
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {t('lockBox.cancel')}
          </Button>
          {phrase === null && (
            <Button
              disabled={
                passwordProblem(password, again) !== null || start.isPending
              }
              onClick={next}
            >
              {start.isPending && <Spinner />}
              {t('lockBox.vault.next')}
            </Button>
          )}
          {phrase !== null && !checking && (
            <Button onClick={() => setChecking(true)}>
              {t('lockBox.vault.wroteItDown')}
            </Button>
          )}
          {phrase !== null && checking && (
            <Button
              disabled={words.some(word => !word.trim()) || finish.isPending}
              onClick={done}
            >
              {finish.isPending && <Spinner />}
              {t('lockBox.vault.finish')}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

function Locked({ vault }: { vault: VaultStatus }) {
  const { t } = useTranslation()
  const unlock = useUnlockBox()
  const [password, setPassword] = useState('')
  const [dialog, setDialog] = useState<'recover' | 'reset' | null>(null)
  const submit = () =>
    unlock.mutate(password, {
      onSuccess: () => setPassword(''),
      onError: error =>
        toast.error(t('lockBox.vault.unlockFailed'), {
          description: errorText(error),
        }),
    })
  return (
    <Alert>
      <Lock />
      <AlertTitle>{t('lockBox.vault.lockedTitle')}</AlertTitle>
      <AlertDescription className="flex flex-col items-stretch gap-2">
        <p>{t('lockBox.vault.lockedDescription')}</p>
        <p className="text-xs">
          {t(secondStepKey(vault.secondStep), {
            name: vault.secondStepName ?? '',
          })}
        </p>
        {unlock.isPending && vault.secondStep === 'phone' && (
          <p className="text-xs font-medium" role="status">
            {t('lockBox.vault.approveOnPhone', {
              name: vault.secondStepName ?? '',
            })}
          </p>
        )}
        <form
          className="flex gap-2"
          onSubmit={event => {
            event.preventDefault()
            submit()
          }}
        >
          <Input
            type="password"
            aria-label={t('lockBox.vault.password')}
            value={password}
            autoComplete="current-password"
            onChange={event => setPassword(event.target.value)}
          />
          <Button type="submit" disabled={!password || unlock.isPending}>
            {unlock.isPending ? <Spinner /> : <LockOpen />}
            {t('lockBox.vault.unlock')}
          </Button>
        </form>
        <div className="flex flex-wrap gap-2">
          <Button
            size="sm"
            variant="link"
            className="px-0"
            onClick={() => setDialog('recover')}
          >
            {t('lockBox.vault.forgot')}
          </Button>
          <Button
            size="sm"
            variant="link"
            className="px-0 text-destructive"
            onClick={() => setDialog('reset')}
          >
            {t('lockBox.vault.reset')}
          </Button>
        </div>
      </AlertDescription>
      {dialog === 'recover' && (
        <RecoverDialog onClose={() => setDialog(null)} />
      )}
      {dialog === 'reset' && <ResetDialog onClose={() => setDialog(null)} />}
    </Alert>
  )
}

function Unlocked({ until, minutes }: { until: number; minutes: number }) {
  const { t } = useTranslation()
  const now = useNow(true, 15_000)
  const lock = useLockBoxNow()
  const setMinutes = useSetUnlockMinutes()
  return (
    <Alert>
      <LockOpen />
      <AlertTitle>{t('lockBox.vault.unlockedTitle')}</AlertTitle>
      <AlertDescription className="flex flex-col items-start gap-2">
        <p>
          {t('lockBox.vault.unlockedUntil', {
            count: minutesLeft(until, now),
            when: new Date(until).toLocaleTimeString(),
          })}
        </p>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            size="sm"
            variant="outline"
            disabled={lock.isPending}
            onClick={() => lock.mutate()}
          >
            <Lock />
            {t('lockBox.vault.lockNow')}
          </Button>
          <Label htmlFor="lock-box-unlock-minutes" className="text-sm">
            {t('lockBox.vault.stayUnlocked')}
          </Label>
          <NativeSelect
            id="lock-box-unlock-minutes"
            value={String(minutes)}
            onChange={event =>
              setMinutes.mutate(Number(event.target.value), {
                onError: error =>
                  toast.error(t('lockBox.saveFailed'), {
                    description: errorText(error),
                  }),
              })
            }
          >
            {unlockChoices(minutes).map(choice => (
              <NativeSelectOption key={choice} value={String(choice)}>
                {t('lockBox.minutes', { count: choice })}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </div>
      </AlertDescription>
    </Alert>
  )
}

/** A forgotten password: the recovery phrase, then a new password */
function RecoverDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const recover = useRecoverBox()
  const [phrase, setPhrase] = useState('')
  const [password, setPassword] = useState('')
  const [again, setAgain] = useState('')
  const submit = () =>
    recover.mutate(
      { phrase, password },
      {
        onSuccess: () => {
          toast.success(t('lockBox.vault.recovered'))
          onClose()
        },
        onError: error =>
          toast.error(t('lockBox.vault.recoverFailed'), {
            description: errorText(error),
          }),
      }
    )
  return (
    <Dialog open onOpenChange={open => !open && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('lockBox.vault.recoverTitle')}</DialogTitle>
          <DialogDescription>
            {t('lockBox.vault.recoverDescription')}
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-3">
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="lock-box-phrase">{t('lockBox.vault.phrase')}</Label>
            <Textarea
              id="lock-box-phrase"
              rows={3}
              value={phrase}
              autoComplete="off"
              spellCheck={false}
              onChange={event => setPhrase(event.target.value)}
            />
          </div>
          <NewPassword
            password={password}
            again={again}
            onPassword={setPassword}
            onAgain={setAgain}
          />
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {t('lockBox.cancel')}
          </Button>
          <Button
            disabled={
              !phrase.trim() ||
              passwordProblem(password, again) !== null ||
              recover.isPending
            }
            onClick={submit}
          >
            {recover.isPending && <Spinner />}
            {t('lockBox.vault.recover')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

/** Lost both: delete everything, after typing RESET */
function ResetDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const reset = useResetBox()
  const [typed, setTyped] = useState('')
  const submit = () =>
    reset.mutate(typed, {
      onSuccess: () => {
        toast.success(t('lockBox.vault.resetDone'))
        onClose()
      },
      onError: error =>
        toast.error(t('lockBox.vault.resetFailed'), {
          description: errorText(error),
        }),
    })
  return (
    <Dialog open onOpenChange={open => !open && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('lockBox.vault.resetTitle')}</DialogTitle>
          <DialogDescription>
            {t('lockBox.vault.resetDescription')}
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="lock-box-reset">
            {t('lockBox.vault.resetType', { word: RESET_CONFIRM })}
          </Label>
          <Input
            id="lock-box-reset"
            value={typed}
            autoComplete="off"
            onChange={event => setTyped(event.target.value)}
          />
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {t('lockBox.cancel')}
          </Button>
          <Button
            variant="destructive"
            disabled={typed.trim() !== RESET_CONFIRM || reset.isPending}
            onClick={submit}
          >
            {reset.isPending && <Spinner />}
            {t('lockBox.vault.resetConfirm')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

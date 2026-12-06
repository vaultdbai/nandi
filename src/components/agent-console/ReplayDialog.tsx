/**
 * "Run again from here": an optional changed instruction and model, then a
 * new run that starts from this run's record up to the step and goes on
 * live. Opens the new run once it started.
 */
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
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
import { Spinner } from '@/components/ui/spinner'
import { Textarea } from '@/components/ui/textarea'
import { useReplayRun } from '@/hooks/useRunReplay'
import { useNavigationStore } from '@/store/navigation-store'
import { replayRequest } from './run-replay-model'

export interface ReplayTarget {
  runId: string
  /** The agent message of the step to run again */
  messageId: string
  /** 1 for the first step */
  step: number
}

export function ReplayDialog({
  target,
  onClose,
}: {
  target: ReplayTarget | null
  onClose: () => void
}) {
  const { t } = useTranslation()
  const replay = useReplayRun()
  const [instruction, setInstruction] = useState('')
  const [model, setModel] = useState('')

  const close = () => {
    setInstruction('')
    setModel('')
    onClose()
  }

  const start = (target: ReplayTarget) => {
    replay.mutate(
      replayRequest(target.runId, target.messageId, instruction, model),
      {
        onSuccess: runId => {
          toast.success(t('runDetail.replay.started', { step: target.step }))
          close()
          useNavigationStore.getState().navigate({ kind: 'run-detail', runId })
        },
        onError: error =>
          toast.error(t('runDetail.replay.failed'), {
            description: error.message,
          }),
      }
    )
  }

  return (
    <Dialog open={target !== null} onOpenChange={open => !open && close()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {t('runDetail.replay.title', { step: target?.step ?? 1 })}
          </DialogTitle>
          <DialogDescription>
            {t('runDetail.replay.description')}
          </DialogDescription>
        </DialogHeader>
        <form
          className="flex flex-col gap-4"
          onSubmit={event => {
            event.preventDefault()
            if (target && !replay.isPending) start(target)
          }}
        >
          <div className="space-y-1.5">
            <Label htmlFor="replay-instruction">
              {t('runDetail.replay.instructionLabel')}
            </Label>
            <Textarea
              id="replay-instruction"
              value={instruction}
              rows={3}
              placeholder={t('runDetail.replay.instructionPlaceholder')}
              onChange={event => setInstruction(event.target.value)}
            />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="replay-model">
              {t('runDetail.replay.modelLabel')}
            </Label>
            <Input
              id="replay-model"
              dir="ltr"
              value={model}
              placeholder={t('runDetail.replay.modelPlaceholder')}
              onChange={event => setModel(event.target.value)}
            />
            <p className="text-xs text-muted-foreground">
              {t('runDetail.replay.modelHint')}
            </p>
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={close}>
              {t('runDetail.replay.cancel')}
            </Button>
            <Button type="submit" disabled={replay.isPending}>
              {replay.isPending && <Spinner />}
              {t('runDetail.replay.start')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}

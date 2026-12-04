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
import { NativeSelect, NativeSelectOption } from '@/components/ui/native-select'
import { useAddAutomation } from '@/hooks/useStandingTrust'
import type { AgentInfo, GatewayAssignment } from '@/lib/bindings'
import { rawError } from '@/lib/friendly-error'

/**
 * "Always hand work like this": the person names the kind of work (the
 * to-do's sentence to start with) and the agent. Saving adds a standing
 * hand-off (Settings › Trust lists it) and hands this to-do over too.
 * Only the person adds one: no tool the model calls does.
 */
export function AlwaysHandDialog({
  todo,
  agents,
  open,
  onOpenChange,
  onHand,
}: {
  todo: GatewayAssignment
  agents: AgentInfo[]
  open: boolean
  onOpenChange: (open: boolean) => void
  onHand: (agentId: string) => void
}) {
  const { t } = useTranslation()
  const add = useAddAutomation()
  const [work, setWork] = useState(todo.request)
  const [agentId, setAgentId] = useState(agents[0]?.id ?? '')
  const save = () => {
    const words = work.trim()
    if (!words || !agentId) return
    add.mutate(
      { work: words, agentId },
      {
        onSuccess: () => {
          onOpenChange(false)
          onHand(agentId)
        },
        onError: error => toast.error(rawError(error)),
      }
    )
  }
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('inbox.todo.always.title')}</DialogTitle>
          <DialogDescription>{t('inbox.todo.always.body')}</DialogDescription>
        </DialogHeader>
        <form
          className="flex flex-col gap-3"
          onSubmit={event => {
            event.preventDefault()
            save()
          }}
        >
          <label className="flex flex-col gap-1 text-sm">
            {t('inbox.todo.always.work')}
            <Input
              value={work}
              maxLength={200}
              onChange={event => setWork(event.target.value)}
            />
          </label>
          <label className="flex flex-col gap-1 text-sm">
            {t('inbox.todo.always.agent')}
            <NativeSelect
              value={agentId}
              onChange={event => setAgentId(event.target.value)}
            >
              {agents.map(agent => (
                <NativeSelectOption key={agent.id} value={agent.id}>
                  {agent.name}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </label>
          <DialogFooter>
            <Button
              type="submit"
              disabled={add.isPending || !work.trim() || !agentId}
            >
              {t('inbox.todo.always.save')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}

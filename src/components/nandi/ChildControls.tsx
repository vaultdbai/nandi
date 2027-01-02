import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Send, Square } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Textarea } from '@/components/ui/textarea'
import {
  messageChildChat,
  stopChildChat,
  stopChildChats,
} from '@/lib/agent-actions'
import { childMessage } from './child-control-model'

/**
 * The person's box in a working child chat: what they type reaches the
 * child's run at its next step, marked as theirs, apart from the parent
 * agent's instructions.
 */
export function ChildMessageBox({
  conversationId,
  agentName,
}: {
  conversationId: string
  agentName: string
}) {
  const { t } = useTranslation()
  const [text, setText] = useState('')
  const [sending, setSending] = useState(false)
  const message = childMessage(text)

  const send = async () => {
    if (!message || sending) return
    setSending(true)
    if (await messageChildChat(conversationId, message)) setText('')
    setSending(false)
  }

  return (
    <div className="mx-auto flex w-full max-w-3xl items-end gap-2">
      <Textarea
        value={text}
        rows={2}
        aria-label={t('childChat.message.label')}
        placeholder={t('childChat.message.placeholder', { name: agentName })}
        onChange={event => setText(event.target.value)}
        onKeyDown={event => {
          if (
            event.key === 'Enter' &&
            !event.shiftKey &&
            !event.nativeEvent.isComposing
          ) {
            event.preventDefault()
            void send()
          }
        }}
      />
      <Button
        size="sm"
        disabled={!message || sending}
        onClick={() => void send()}
      >
        <Send />
        {t('childChat.message.send')}
      </Button>
    </div>
  )
}

/** Stops one child chat from its card in the parent chat */
export function StopChildButton({
  conversationId,
}: {
  conversationId: string
}) {
  const { t } = useTranslation()
  const [stopping, setStopping] = useState(false)
  return (
    <Button
      size="sm"
      variant="ghost"
      disabled={stopping}
      onClick={() => {
        setStopping(true)
        void stopChildChat(conversationId).then(ok => {
          if (!ok) setStopping(false)
        })
      }}
    >
      <Square />
      {t('childChat.stop')}
    </Button>
  )
}

/** Stops every child chat the parent's run waits on; the run goes on */
export function StopChildrenButton({ runId }: { runId: string }) {
  const { t } = useTranslation()
  const [stopping, setStopping] = useState(false)
  return (
    <Button
      size="sm"
      variant="outline"
      disabled={stopping}
      onClick={() => {
        setStopping(true)
        void stopChildChats(runId).then(ok => {
          if (!ok) setStopping(false)
        })
      }}
    >
      <Square />
      {t('childChat.stopAll')}
    </Button>
  )
}

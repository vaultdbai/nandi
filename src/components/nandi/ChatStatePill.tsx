import { useTranslation } from 'react-i18next'
import { Badge } from '@/components/ui/badge'
import { AGENT_STATUS_STYLES } from '@/components/agent-console/agent-status'
import type { ChatState } from '@/lib/bindings'
import type { AgentStatus } from '@/types/agent'
import { cn } from '@/lib/utils'

/** A chat's state wears the colours of the matching agent status */
const STATE_STATUS: Record<ChatState, AgentStatus> = {
  waiting: 'waitingApproval',
  working: 'running',
  failed: 'error',
  done: 'idle',
}

/** The small pill on a chat row: Waiting, Working, Failed or Done */
export function ChatStatePill({
  state,
  className,
}: {
  state: ChatState
  className?: string
}) {
  const { t } = useTranslation()
  const style = AGENT_STATUS_STYLES[STATE_STATUS[state]]
  return (
    <Badge
      variant="outline"
      className={cn(
        'shrink-0 gap-1.5 rounded-full',
        style.pillClassName,
        className
      )}
    >
      <span
        aria-hidden
        className={cn('size-1.5 rounded-full', style.dotClassName)}
      />
      {t(`nandiHome.state.${state}`)}
    </Badge>
  )
}

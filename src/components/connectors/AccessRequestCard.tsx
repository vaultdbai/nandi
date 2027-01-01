import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Check, Clock, KeyRound, X } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { Checkbox } from '@/components/ui/checkbox'
import { Label } from '@/components/ui/label'
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group'
import { useNow } from '@/components/agents/task-utils'
import { approvalClock, minutes } from '@/components/inbox/approval-model'
import { ReportTrackerLink } from '@/components/agent-console/ReportTrackerLink'
import { useAgents } from '@/hooks/useAgents'
import { client } from '@/lib/client'
import type { AccessChoice } from '@/lib/bindings'
import { cn } from '@/lib/utils'
import {
  accessChoices,
  accessSentence,
  agentLabel,
  answerMailboxes,
  bareSite,
  canChooseMailboxes,
  decidedKey,
  DEFAULT_AGENT_SCOPE,
  rawSiteHost,
  siteAnswers,
  type AccessRequest,
} from './access-model'

interface AccessRequestCardProps {
  approvalId: string
  request: AccessRequest
  status: 'pending' | 'approved' | 'rejected' | 'expired'
  createdAt: number
  expiresAt?: number | null
  /** Who's asking, by name; else from the agent id */
  agentName?: string
  /** Shows the answers; a read-only transcript leaves them out */
  interactive: boolean
  className?: string
}

/**
 * An agent asking for access to the person's email, calendar, files or a
 * connector: Allow once, Allow for this agent (saved or this computer
 * only), or Don't allow. A policy that asks every time offers only once.
 * A browser pilot asking to open a site, or an agent's own web call that
 * was refused one: one click allows the host or `*.` its registrable domain,
 * once or always for the agent, or Don't allow. A write into a shared
 * folder the agent may only read: Allow once, Always for this folder, or
 * Don't allow.
 */
export function AccessRequestCard({
  approvalId,
  request,
  status,
  createdAt,
  expiresAt,
  agentName,
  interactive,
  className,
}: AccessRequestCardProps) {
  const { t } = useTranslation()
  const [submitting, setSubmitting] = useState(false)
  const [scope, setScope] = useState<AccessChoice>(DEFAULT_AGENT_SCOPE)
  // The mailboxes the person unticked for "Allow for this agent"
  const [unticked, setUnticked] = useState<string[]>([])
  // What this card answered, until the run record carries it
  const [answered, setAnswered] = useState<AccessChoice | null>(null)
  const pending = status === 'pending' && !answered
  const now = useNow(pending, 30_000)
  const clock = approvalClock(now, createdAt, expiresAt ?? null)
  const agents = useAgents()
  const who =
    agentName ??
    agents.data?.find(agent => agent.id === request.agent)?.name ??
    agentLabel(request.agent)
  const sentence = accessSentence(request, who)
  const choices = accessChoices(request)
  const site = request.site
  const rawHost = site ? rawSiteHost(site) : null
  const folder = request.family === 'folder'
  const forAgent = !site && !folder && choices.includes('allowSaved')
  const always = site !== null && choices.includes('allowSaved')
  const folderAlways = folder && choices.includes('allowSaved')
  const chooseMailboxes = forAgent && canChooseMailboxes(request)
  const mailboxes = answerMailboxes(request, unticked)
  const noMailbox = mailboxes !== null && mailboxes.length === 0

  const answer = async (choice: AccessChoice, subdomains = false) => {
    setSubmitting(true)
    const result = await client.answerAccessRequest(
      approvalId,
      choice,
      site !== null && subdomains,
      choice === 'allowSaved' || choice === 'allowLocal' ? mailboxes : null
    )
    if (result.status === 'error') {
      toast.error(t('access.answerFailed'), { description: result.error })
      setSubmitting(false)
      return
    }
    setAnswered(choice)
  }

  const decided =
    status === 'pending'
      ? answered
      : decidedKey({ ...request, choice: request.choice ?? answered }, status)

  return (
    <Card
      data-testid="access-request-card"
      className={cn(
        'gap-3 px-4 py-4 shadow-none',
        pending && 'border-warning/40 bg-warning/5',
        className
      )}
    >
      <div className="flex items-start gap-3">
        <KeyRound
          aria-hidden
          className={cn(
            'mt-0.5 size-4 shrink-0',
            pending ? 'text-warning' : 'text-muted-foreground'
          )}
        />
        <div className="min-w-0 flex-1 space-y-1">
          <p className="text-xs font-medium tracking-wide text-muted-foreground uppercase">
            {t('access.label')}
          </p>
          <p className="text-sm font-medium break-words text-foreground">
            {t(`access.sentence.${sentence.key}`, sentence.values)}
          </p>
          {site && rawHost && (
            <p
              data-testid="access-site-raw"
              className="font-mono text-xs break-all text-muted-foreground"
            >
              {t('access.site.raw', { host: rawHost })}
            </p>
          )}
          {site && site.localPort == null && (
            <p
              className="flex flex-wrap gap-x-3 gap-y-1"
              data-testid="access-site-report"
            >
              {site.also.length > 0 && (
                <span data-testid="access-site-all">
                  {t('access.site.needsAll', { count: site.also.length + 1 })}
                </span>
              )}
              {[site.host, ...site.also].map(host => (
                <ReportTrackerLink key={host} report="tracker" host={host} />
              ))}
            </p>
          )}
          {site?.reason && (
            <p className="text-sm break-words text-muted-foreground">
              {t('access.site.reason', { reason: site.reason })}
            </p>
          )}
          {request.mailboxes.length > 0 && (
            <p
              data-testid="access-mailboxes"
              className="text-sm break-words text-muted-foreground"
            >
              {t('access.mailboxes', { list: request.mailboxes.join(', ') })}
            </p>
          )}
          {request.details.length > 0 && (
            <ul className="list-disc space-y-0.5 ps-5 text-sm text-muted-foreground">
              {request.details.map(detail => (
                <li key={detail}>{detail}</li>
              ))}
            </ul>
          )}
          {request.askEveryTime && (
            <p className="text-xs text-muted-foreground">
              {t('access.askEveryTime')}
            </p>
          )}
          {pending && (
            <p className="flex items-center gap-1 text-xs text-muted-foreground">
              <Clock aria-hidden className="size-3" />
              {clock.kind === 'expiresIn'
                ? t('approval.expiresIn', { minutes: minutes(clock.ms) })
                : clock.kind === 'waiting'
                  ? t('approval.waiting', { minutes: minutes(clock.ms) })
                  : t('approval.expiring')}
            </p>
          )}
        </div>
      </div>

      {decided && (
        <p
          data-testid="access-decided"
          className="flex items-center gap-1.5 text-sm text-muted-foreground"
        >
          {decided === 'deny' || decided === 'expired' ? (
            <X aria-hidden className="size-4" />
          ) : (
            <Check aria-hidden className="size-4 text-success" />
          )}
          {site && decided === 'allowSaved'
            ? request.decidedBy
              ? t('access.site.alwaysBy', { who: request.decidedBy })
              : t('access.site.always')
            : folder && decided === 'allowSaved'
              ? request.decidedBy
                ? t('access.folder.alwaysBy', { who: request.decidedBy })
                : t('access.folder.always')
              : request.decidedBy
                ? t(`access.decidedBy.${decided}`, { who: request.decidedBy })
                : t(`access.decided.${decided}`)}
          {site?.subdomains && decided !== 'deny' && decided !== 'expired' && (
            <span>· {t('access.site.withSubdomains')}</span>
          )}
          {request.grantedMailboxes && (
            <span>
              ·{' '}
              {t('access.onlyMailboxes', {
                list: request.grantedMailboxes.join(', '),
              })}
            </span>
          )}
        </p>
      )}

      {pending && interactive && (
        <div className="space-y-3">
          {chooseMailboxes && (
            <fieldset
              className="space-y-1.5"
              data-testid="access-choose-mailboxes"
            >
              <legend className="text-sm text-muted-foreground">
                {t('access.chooseMailboxes')}
              </legend>
              {request.mailboxes.map(mailbox => (
                <div key={mailbox} className="flex items-center gap-2">
                  <Checkbox
                    id={`${approvalId}-mailbox-${mailbox}`}
                    checked={!unticked.includes(mailbox)}
                    onCheckedChange={value =>
                      setUnticked(current =>
                        value === true
                          ? current.filter(m => m !== mailbox)
                          : [...current, mailbox]
                      )
                    }
                  />
                  <Label
                    htmlFor={`${approvalId}-mailbox-${mailbox}`}
                    className="font-normal"
                  >
                    {mailbox}
                  </Label>
                </div>
              ))}
            </fieldset>
          )}
          {forAgent && (
            <RadioGroup
              value={scope}
              onValueChange={value => setScope(value as AccessChoice)}
              aria-label={t('access.scopeLabel')}
              className="gap-2"
            >
              <div className="flex items-center gap-2">
                <RadioGroupItem id={`${approvalId}-saved`} value="allowSaved" />
                <Label htmlFor={`${approvalId}-saved`} className="font-normal">
                  {t('access.scope.saved')}
                </Label>
              </div>
              <div className="flex items-center gap-2">
                <RadioGroupItem id={`${approvalId}-local`} value="allowLocal" />
                <Label htmlFor={`${approvalId}-local`} className="font-normal">
                  {t('access.scope.local')}
                </Label>
              </div>
            </RadioGroup>
          )}
          <div className="flex flex-wrap justify-end gap-2">
            <Button
              size="sm"
              variant="outline"
              disabled={submitting}
              onClick={() => void answer('deny')}
            >
              <X />
              {t('access.deny')}
            </Button>
            {site ? (
              siteAnswers(site, always).map((option, index) => (
                <Button
                  key={option.labelKey}
                  size="sm"
                  variant={index === 0 ? 'default' : 'outline'}
                  disabled={submitting}
                  onClick={() => void answer(option.choice, option.subdomains)}
                >
                  {option.choice === 'allowSaved' && <Check />}
                  {t(option.labelKey, {
                    host: bareSite(site.display),
                    domain: bareSite(site.wildcardDisplay ?? site.display),
                    port: site.localPort,
                    count: site.also.length + 1,
                  })}
                </Button>
              ))
            ) : (
              <Button
                size="sm"
                variant={forAgent ? 'outline' : 'default'}
                disabled={submitting}
                onClick={() => void answer('allowOnce')}
              >
                {t('access.allowOnce')}
              </Button>
            )}
            {folderAlways && (
              <Button
                size="sm"
                variant="outline"
                disabled={submitting}
                onClick={() => void answer('allowSaved')}
              >
                <Check />
                {t('access.folder.allowAlways')}
              </Button>
            )}
            {forAgent && (
              <Button
                size="sm"
                disabled={submitting || noMailbox}
                onClick={() => void answer(scope)}
              >
                <Check />
                {t('access.allowForAgent')}
              </Button>
            )}
          </div>
        </div>
      )}
    </Card>
  )
}

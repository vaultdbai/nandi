import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { useAgents } from '@/hooks/useAgents'
import {
  useDelegationAutomationsLocked,
  useStandingApprovalsLocked,
} from '@/hooks/useManagedPolicy'
import {
  useRemoveAutoApproveRule,
  useRemoveAutomation,
  useRemoveBrowserProfile,
  useRemovePhoneTrust,
  useRemovePilotGrant,
  useRemoveTrackerGrant,
  useRemoveTrustedSignIn,
  useRevokeTrustedAccess,
  useStandingTrust,
} from '@/hooks/useStandingTrust'
import { BROWSER_LABELS } from '@/lib/browser-profile'
import { openSettings } from '@/lib/settings-nav'
import { ruleLabel } from '../auto-approve/auto-approve-model'
import { ManagedByOrgNotice } from '../ManagedByOrgNotice'
import { SettingsSectionFrame } from '../SettingsFrame'
import { lockKey } from './lock-box-model'
import { isTrustEmpty } from './trust-model'

/** Commands reject with the core's error string, not an `Error` */
function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

/**
 * Settings › Trust: every standing yes in one place, read from where each
 * is kept. It only shows and removes: nothing is granted here.
 */
export function TrustSection() {
  const { t } = useTranslation()
  const trust = useStandingTrust()
  const locked = useStandingApprovalsLocked()
  const automationsLocked = useDelegationAutomationsLocked()
  const { data: agents = [] } = useAgents()
  const removePhone = useRemovePhoneTrust()
  const removeSignIn = useRemoveTrustedSignIn()
  const removeRule = useRemoveAutoApproveRule()
  const revokeAccess = useRevokeTrustedAccess()
  const removeTracker = useRemoveTrackerGrant()
  const removePilot = useRemovePilotGrant()
  const removeProfile = useRemoveBrowserProfile()
  const removeAutomation = useRemoveAutomation()
  const nameOf = (id: string) => agents.find(a => a.id === id)?.name ?? id
  const since = (at: number) =>
    t('standingTrust.since', { when: new Date(at).toLocaleDateString() })
  // A grant from before Nandi 0.3.4 has no date
  const sinceIfKnown = (at: number | null) =>
    at === null ? undefined : since(at)
  const failed = (error: unknown) =>
    toast.error(t('standingTrust.removeFailed'), {
      description: errorText(error),
    })
  const data = trust.data

  return (
    <SettingsSectionFrame
      title={t('settings.section.trust')}
      description={t('standingTrust.description')}
    >
      {locked && <ManagedByOrgNotice what={t('managedPolicy.standingOff')} />}
      {automationsLocked && (
        <ManagedByOrgNotice what={t('managedPolicy.automationsOff')} />
      )}
      {trust.isPending && <Skeleton className="h-32 w-full" />}
      {trust.isError && (
        <Alert variant="destructive">
          <AlertDescription>{t('standingTrust.loadFailed')}</AlertDescription>
        </Alert>
      )}
      {data && isTrustEmpty(data) && (
        <p className="text-sm text-muted-foreground">
          {t('standingTrust.empty')}
        </p>
      )}
      {data && data.phones.length > 0 && (
        <Group title={t('standingTrust.phones')}>
          {data.phones.map(phone => (
            <Row
              key={`${phone.deviceId} ${phone.tool}`}
              text={t('standingTrust.phone', {
                phone: phone.deviceName,
                action: t(`devices.trust.tool.${phone.tool}`, {
                  defaultValue: phone.tool,
                }),
              })}
              detail={since(phone.grantedAt)}
              onRemove={() =>
                removePhone.mutate(
                  { deviceId: phone.deviceId, tool: phone.tool },
                  { onError: failed }
                )
              }
            />
          ))}
        </Group>
      )}
      {data && data.signIns.length > 0 && (
        <Group title={t('standingTrust.signIns')}>
          {data.signIns.map(grant => (
            <Row
              key={`${grant.agentId} ${grant.site}`}
              text={t('lockBox.signIns.always', {
                agent: nameOf(grant.agentId),
                site: grant.site,
              })}
              detail={since(grant.grantedAt)}
              onRemove={() =>
                removeSignIn.mutate(
                  { agentId: grant.agentId, site: grant.site },
                  { onError: failed }
                )
              }
            />
          ))}
        </Group>
      )}
      {data && data.trackers.length > 0 && (
        <Group title={t('standingTrust.trackers')}>
          {data.trackers.map(grant => (
            <Row
              key={`${grant.agentId} ${grant.host}`}
              text={t('standingTrust.tracker', {
                agent: nameOf(grant.agentId),
                host: grant.host,
              })}
              detail={since(grant.grantedAt)}
              onRemove={() =>
                removeTracker.mutate(
                  { agentId: grant.agentId, host: grant.host },
                  { onError: failed }
                )
              }
            />
          ))}
        </Group>
      )}
      {data && data.pilots.length > 0 && (
        <Group title={t('standingTrust.pilots')}>
          {data.pilots.map(grant => (
            <Row
              key={`${grant.agentId} ${grant.pilotId} ${grant.capability}`}
              text={t('standingTrust.pilot', {
                agent: nameOf(grant.agentId),
                pilot: grant.pilotName,
                capability: t(`pilots.capability.${grant.capability}`, {
                  defaultValue: grant.capability,
                }),
              })}
              detail={sinceIfKnown(grant.grantedAt)}
              onRemove={() =>
                removePilot.mutate(
                  {
                    agentId: grant.agentId,
                    pilotId: grant.pilotId,
                    capability: grant.capability,
                  },
                  { onError: failed }
                )
              }
            />
          ))}
        </Group>
      )}
      {data && data.browserProfiles.length > 0 && (
        <Group title={t('standingTrust.browserProfiles')}>
          {data.browserProfiles.map(grant => (
            <Row
              key={grant.agentId}
              text={t('standingTrust.browserProfile', {
                agent: nameOf(grant.agentId),
                browser: BROWSER_LABELS[grant.browser],
              })}
              detail={sinceIfKnown(grant.grantedAt)}
              onRemove={() =>
                removeProfile.mutate(grant.agentId, { onError: failed })
              }
            />
          ))}
        </Group>
      )}
      {data && data.automations.length > 0 && (
        <Group title={t('standingTrust.automations')}>
          {data.automations.map(rule => (
            <Row
              key={rule.id}
              text={t('standingTrust.automation', {
                work: rule.work,
                agent: nameOf(rule.agent),
              })}
              onRemove={() =>
                removeAutomation.mutate(rule.id, { onError: failed })
              }
            />
          ))}
        </Group>
      )}
      {data && data.autoApprove.length > 0 && (
        <Group title={t('standingTrust.autoApprove')}>
          {data.autoApprove.map(rule => {
            const label = ruleLabel(rule.match)
            return (
              <Row
                key={rule.id}
                text={t(label.key, label.values)}
                onRemove={() =>
                  removeRule.mutate(
                    { rules: data.autoApprove, id: rule.id },
                    { onError: failed }
                  )
                }
              />
            )
          })}
        </Group>
      )}
      {data && data.connectorAccess.length > 0 && (
        <Group title={t('standingTrust.access')}>
          {data.connectorAccess.map(grant => (
            <Row
              key={`${grant.agent} ${grant.connector} ${grant.access} ${grant.scope}`}
              text={t('standingTrust.accessRow', {
                agent: nameOf(grant.agent),
                connector: grant.connector,
                access: t(`grants.access.${grant.access}`),
              })}
              detail={t(`grants.scope.${grant.scope}`)}
              onRemove={() => revokeAccess.mutate(grant, { onError: failed })}
            />
          ))}
        </Group>
      )}
      {data && data.keys.length > 0 && (
        <Group title={t('standingTrust.keys')}>
          {data.keys.map(key => (
            <li
              key={key.name}
              className="flex flex-wrap items-center gap-3 px-3 py-2 text-sm"
            >
              <span className="min-w-0 flex-1">
                {t('standingTrust.key', {
                  key: key.name,
                  agents:
                    key.agents.map(nameOf).join(', ') || t('lockBox.noneSet'),
                  sites: key.hosts.join(', ') || t('lockBox.noneSet'),
                })}
                <span className="block text-xs text-muted-foreground">
                  {t(lockKey(key.lock))}
                </span>
              </span>
              <Button
                size="sm"
                variant="outline"
                onClick={() => openSettings('lockBox')}
              >
                {t('standingTrust.openLockBox')}
              </Button>
            </li>
          ))}
        </Group>
      )}
    </SettingsSectionFrame>
  )
}

function Group({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-2" aria-label={title}>
      <h3 className="text-sm font-semibold">{title}</h3>
      <ul className="flex flex-col divide-y rounded-lg border">{children}</ul>
    </section>
  )
}

function Row({
  text,
  detail,
  onRemove,
}: {
  text: string
  detail?: string
  onRemove: () => void
}) {
  const { t } = useTranslation()
  return (
    <li className="flex flex-wrap items-center gap-3 px-3 py-2 text-sm">
      <span className="min-w-0 flex-1">
        {text}
        {detail && (
          <span className="block text-xs text-muted-foreground">{detail}</span>
        )}
      </span>
      <Button
        size="sm"
        variant="outline"
        aria-label={t('standingTrust.removeLabel', { what: text })}
        onClick={onRemove}
      >
        {t('standingTrust.remove')}
      </Button>
    </li>
  )
}

import { useTranslation } from 'react-i18next'
import { CircleCheck, Network } from 'lucide-react'
import {
  BackupNudge,
  GetStarted,
  WelcomeStrip,
} from '@/components/dashboard/FirstRunHints'
import { isFreshDashboard } from '@/components/dashboard/dashboard-model'
import { Inbox } from '@/components/inbox/Inbox'
import { AddTodo } from '@/components/inbox/TodoParts'
import { useTodos } from '@/hooks/useInbox'
import { LlmKeyNotice } from '@/components/layout/LlmKeyNotice'
import { MachineHomeItem } from '@/components/machine/MachineHomeItem'
import { RecentChanges } from '@/components/live/RecentChanges'
import { Button } from '@/components/ui/button'
import { ScrollArea } from '@/components/ui/scroll-area'
import { Skeleton } from '@/components/ui/skeleton'
import { useHomeFeed } from '@/hooks/useHome'
import { useRelay } from '@/hooks/useRelay'
import { useDashboard, useDashboardError } from '@/store/agent-store'
import { loadDashboard } from '@/lib/agent-sync'
import { useNavigationStore, type View } from '@/store/navigation-store'
import { ViewHeader } from '@/components/views/ViewHeader'
import { NandiDigest } from './NandiDigest'
import { ProblemsSection } from './ProblemsSection'
import { EmailTodo } from './EmailTodo'

const navigate = (view: View) => useNavigationStore.getState().navigate(view)

/**
 * The Inbox page (`HomeView`): does anything need me? Problems on this
 * computer first (a download that failed, Docker off), then nudges, Nandi's
 * digest and email to-do, then the Inbox (fix it here) with my to-dos in
 * full, grouped Do now, Check and close, Reminders, then Recent changes.
 * Until Docker answers, a calm line says agents can talk but not act, with
 * Set up. Running and finished work live in the work tray on every page, and
 * in History. A fresh install shows what to do first instead of empty
 * sections.
 */
export function HomeView({
  welcome,
}: {
  /** Just set up: greet the packs installed */
  welcome?: { packIds: string[] }
}) {
  const { t } = useTranslation()
  const dashboard = useDashboard()
  const dashboardError = useDashboardError()
  const home = useHomeFeed()
  const inboxItems = home.inbox.items.length
  // Open or recently done to-dos: the Inbox shows them, working ones too
  const todos = useTodos().data?.length ?? 0
  // "No model" is an Inbox item; on a fresh install it's the banner instead
  const waitingOnYou = home.inbox.items.filter(
    item => item.kind !== 'noModel'
  ).length
  const fresh =
    dashboard !== null &&
    isFreshDashboard(dashboard) &&
    waitingOnYou === 0 &&
    home.running.length === 0 &&
    home.recent.length === 0

  return (
    <div className="flex h-full min-h-0 flex-col">
      <ViewHeader title={t('nav.inbox')} />
      <ScrollArea className="min-h-0 flex-1">
        <div className="mx-auto flex w-full max-w-4xl flex-col gap-6 p-6">
          <ProblemsSection />
          {fresh && <LlmKeyNotice className="m-0" />}
          <MachineHomeItem />
          {welcome && welcome.packIds.length > 0 && (
            <WelcomeStrip packIds={welcome.packIds} />
          )}
          {dashboard && <BackupNudge snapshot={dashboard} />}
          <EmailTodo />
          <NandiDigest />
          {dashboard === null && dashboardError !== null ? (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <p
                  className="text-sm text-muted-foreground"
                  data-testid="home-dashboard-error"
                >
                  {t('home.dashboardError')}
                </p>
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => void loadDashboard()}
                >
                  {t('home.retry')}
                </Button>
              </div>
              {inboxItems > 0 || todos > 0 ? <Inbox /> : null}
            </>
          ) : dashboard === null || home.isPending ? (
            <HomeSkeleton />
          ) : fresh ? (
            <GetStarted snapshot={dashboard} />
          ) : (
            <>
              <NetworkLine />
              {inboxItems > 0 || todos > 0 ? (
                <Inbox />
              ) : (
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <p className="flex items-center gap-2 text-sm text-muted-foreground">
                    <CircleCheck aria-hidden className="size-4 text-success" />
                    {t('home.quiet')}
                  </p>
                  <AddTodo />
                </div>
              )}
              <RecentChanges />
            </>
          )}
        </div>
      </ScrollArea>
    </div>
  )
}

/** One line about the network, never "Relay unavailable" */
function NetworkLine() {
  const { t } = useTranslation()
  const { status } = useRelay()
  if (status?.connected) {
    return (
      <p
        className="flex items-center gap-2 text-sm text-muted-foreground"
        data-testid="home-network"
      >
        <Network aria-hidden className="size-4 text-success" />
        {t('home.network.connected', {
          count: Math.max(0, status.instancesOnline - 1),
        })}
      </p>
    )
  }
  return (
    <p
      className="flex flex-wrap items-center gap-2 text-sm text-muted-foreground"
      data-testid="home-network"
    >
      <Network aria-hidden className="size-4" />
      {t('home.network.notConnected')}
      <Button
        size="sm"
        variant="link"
        className="h-auto p-0"
        onClick={() => navigate({ kind: 'network', tab: 'connection' })}
      >
        {t('home.network.join')}
      </Button>
    </p>
  )
}

function HomeSkeleton() {
  return (
    <div className="flex flex-col gap-3" data-testid="home-loading">
      <Skeleton className="h-20 w-full" />
      <Skeleton className="h-20 w-full" />
    </div>
  )
}

import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Plug, Plus } from 'lucide-react'
import { toast } from 'sonner'
import { VerificationBadge } from '@/components/marketplace/VerificationBadge'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from '@/components/ui/alert-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import {
  useFoundServers,
  useFoundServersOffered,
  useMcpSignIn,
  useConnectorGrants,
  useRegistryConnectors,
  useRemoveConnector,
} from '@/hooks/useConnectorHub'
import { useConnectors, type ConnectorDetails } from '@/hooks/useConnectors'
import type { ConnectorEntry, McpServerInput } from '@/lib/bindings'
import {
  ConnectorConsentDialog,
  type ConsentTarget,
} from './ConnectorConsentDialog'
import { entryState, filterEntries } from './consent-model'
import { AddMcpServerDialog } from './AddMcpServerDialog'
import { FindInClaudeCodeButton, FoundCard } from './FoundInClaudeCode'
import { foundToShow } from './found-servers-model'
import { reviewOfInstalled } from './add-server-model'
import {
  grantedAgents,
  serverStatus,
  toolCounts,
  type ServerStatus,
} from './server-status-model'
import { PublishConnectorDialog } from './PublishConnectorDialog'

/**
 * Library › Connectors: Browse lists the registries' connectors with
 * Install or Update (through the consent dialog); Installed lists the
 * package connectors with their version, source, Remove and (made here)
 * Publish.
 */
export function PackageConnectorsSection({
  tab,
  search,
}: {
  tab: 'installed' | 'browse'
  search: string
}) {
  const { t } = useTranslation()
  return (
    <section className="mt-6 space-y-3" aria-labelledby="package-connectors">
      <h2 id="package-connectors" className="text-sm font-semibold">
        {tab === 'browse'
          ? t('packageConnectors.browseTitle')
          : t('packageConnectors.installedTitle')}
      </h2>
      {tab === 'browse' ? (
        <RegistryList search={search} />
      ) : (
        <InstalledList search={search} />
      )}
    </section>
  )
}

function SectionGrid({ children }: { children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-1 gap-3 md:grid-cols-2 xl:grid-cols-3">
      {children}
    </div>
  )
}

function RegistryList({ search }: { search: string }) {
  const { t } = useTranslation()
  const entries = useRegistryConnectors()
  const [target, setTarget] = useState<ConsentTarget | null>(null)
  if (entries.isPending) return <Skeleton className="h-24 rounded-xl" />
  if (entries.error) {
    return <p className="text-sm text-destructive">{String(entries.error)}</p>
  }
  const shown = filterEntries(entries.data, search)
  return (
    <>
      {shown.length === 0 ? (
        <p className="text-sm text-muted-foreground">
          {t('packageConnectors.noneListed')}
        </p>
      ) : (
        <SectionGrid>
          {shown.map(entry => (
            <RegistryCard
              key={`${entry.registry}:${entry.id}`}
              entry={entry}
              onInstall={() =>
                setTarget({
                  registryUrl: entry.registry,
                  connectorId: entry.id,
                })
              }
            />
          ))}
        </SectionGrid>
      )}
      <ConnectorConsentDialog
        target={target}
        onOpenChange={open => !open && setTarget(null)}
      />
    </>
  )
}

function RegistryCard({
  entry,
  onInstall,
}: {
  entry: ConnectorEntry
  onInstall: () => void
}) {
  const { t } = useTranslation()
  const state = entryState(entry)
  return (
    <article
      data-testid={`registry-connector-${entry.id}`}
      className="flex flex-col gap-2 rounded-xl border bg-card p-4 text-card-foreground shadow-xs"
    >
      <div className="flex items-start gap-2">
        <Plug aria-hidden className="mt-0.5 size-4 text-muted-foreground" />
        <div className="min-w-0 flex-1">
          <h3 className="truncate text-sm font-medium">{entry.name}</h3>
          <p className="text-xs text-muted-foreground">
            {t('connectorConsent.by', { publisher: entry.publisher })}
          </p>
        </div>
        {state !== 'install' && (
          <Badge variant="secondary">
            {state === 'update'
              ? t('packageConnectors.updateAvailable')
              : t('packageConnectors.installed')}
          </Badge>
        )}
      </div>
      <p className="line-clamp-2 text-sm text-muted-foreground">
        {entry.description}
      </p>
      <div className="mt-auto flex flex-wrap items-center gap-2">
        <VerificationBadge verified={entry.verified} />
        <Badge variant="outline">
          {t('connectorConsent.version', { version: entry.version })}
        </Badge>
        <span className="flex-1" />
        {state !== 'installed' && (
          <Button size="sm" variant="outline" onClick={onInstall}>
            {state === 'update'
              ? t('connectorConsent.update')
              : t('connectorConsent.install')}
          </Button>
        )}
      </div>
    </article>
  )
}

/**
 * Installed, added and found MCP servers in one list. Found ones (from
 * Claude Code) show on the first open with something to review, and
 * whenever the person asks; each is inactive until reviewed.
 */
function InstalledList({ search }: { search: string }) {
  const { t } = useTranslation()
  const connectors = useConnectors()
  const found = useFoundServers(true)
  const markOffered = useFoundServersOffered().mutate
  const [publishing, setPublishing] = useState<ConnectorDetails | null>(null)
  const [adding, setAdding] = useState(false)
  const [review, setReview] = useState<McpServerInput | null>(null)
  const [asked, setAsked] = useState(false)
  const query = search.trim().toLowerCase()
  const matches = (name: string) => !query || name.toLowerCase().includes(query)
  const packages = (connectors.data ?? []).filter(
    connector => connector.package && matches(connector.name)
  )
  const added = (connectors.data ?? []).flatMap(
    connector => connector.package?.importedFrom ?? []
  )
  const toReview = foundToShow(found.data?.servers ?? [], added)
  // The first open with something to review offers them once by itself
  const offerNow = found.data?.offer === true && toReview.length > 0
  useEffect(() => {
    if (offerNow) markOffered()
  }, [offerNow, markOffered])
  const foundShown =
    asked || offerNow ? toReview.filter(server => matches(server.name)) : []

  const findAgain = () => {
    setAsked(true)
    void found.refetch().then(result => {
      const count = foundToShow(result.data?.servers ?? []).length
      if (count === 0) toast.info(t('foundServers.none'))
    })
  }

  if (connectors.isPending) return <Skeleton className="h-24 rounded-xl" />
  return (
    <>
      <div className="flex flex-wrap gap-2">
        <Button size="sm" variant="outline" onClick={() => setAdding(true)}>
          <Plus />
          {t('addServer.button')}
        </Button>
        <FindInClaudeCodeButton onClick={findAgain} />
      </div>
      {foundShown.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t('foundServers.description')}
        </p>
      )}
      {packages.length === 0 && foundShown.length === 0 ? (
        <p className="text-sm text-muted-foreground">
          {t('packageConnectors.noneInstalled')}
        </p>
      ) : (
        <SectionGrid>
          {packages.map(connector => (
            <InstalledCard
              key={connector.id}
              connector={connector}
              onPublish={() => setPublishing(connector)}
              onReview={setReview}
            />
          ))}
          {foundShown.map(server => (
            <FoundCard
              key={server.key}
              server={server}
              onReview={() => setReview(server.review)}
            />
          ))}
        </SectionGrid>
      )}
      <PublishConnectorDialog
        connector={publishing}
        onOpenChange={open => !open && setPublishing(null)}
      />
      <AddMcpServerDialog
        open={adding || review !== null}
        review={review}
        onOpenChange={open => {
          if (!open) {
            setAdding(false)
            setReview(null)
          }
        }}
      />
    </>
  )
}

const STATUS_BADGE: Record<
  ServerStatus,
  'secondary' | 'outline' | 'destructive'
> = {
  ready: 'secondary',
  needsSignIn: 'outline',
  failing: 'destructive',
}

/** Status, tools and the agents granted it, for one installed server */
function ServerFacts({ connector }: { connector: ConnectorDetails }) {
  const { t } = useTranslation()
  const grants = useConnectorGrants()
  const status = serverStatus(connector)
  const counts = toolCounts(connector)
  const agents = grantedAgents(grants.data ?? [], connector.id)
  return (
    <div className="space-y-1 text-xs text-muted-foreground">
      <div className="flex flex-wrap items-center gap-2">
        <Badge
          variant={STATUS_BADGE[status]}
          data-testid={`server-status-${connector.id}`}
        >
          {t(`serverStatus.${status}`)}
        </Badge>
        <span>
          {counts.read + counts.write === 0
            ? t('serverStatus.noTools')
            : t('serverStatus.tools', counts)}
        </span>
      </div>
      <p>
        {agents.length === 0
          ? t('serverStatus.noAgents')
          : t('serverStatus.agents', { agents: agents.join(', ') })}
      </p>
      {status === 'failing' && (
        <p className="break-words text-destructive">
          {connector.status.error} {t('serverStatus.fix')}
        </p>
      )}
    </div>
  )
}

function InstalledCard({
  connector,
  onPublish,
  onReview,
}: {
  connector: ConnectorDetails
  onPublish: () => void
  /** Check an added server's tools again */
  onReview: (review: McpServerInput) => void
}) {
  const { t } = useTranslation()
  const remove = useRemoveConnector()
  const pkg = connector.package
  const review = () =>
    pkg && onReview(reviewOfInstalled(connector.id, connector.name, pkg))
  const signIn = useMcpSignIn(connector.id, () => {
    toast.success(t('serverStatus.signedIn', { name: connector.name }))
    review()
  })
  if (!pkg) return null
  const madeHere = pkg.registry === null && !pkg.local
  return (
    <article
      data-testid={`package-connector-${connector.id}`}
      className="flex flex-col gap-2 rounded-xl border bg-card p-4 text-card-foreground shadow-xs"
    >
      <div className="flex items-start gap-2">
        <Plug aria-hidden className="mt-0.5 size-4 text-muted-foreground" />
        <div className="min-w-0 flex-1">
          <h3 className="truncate text-sm font-medium">{connector.name}</h3>
          <p className="truncate text-xs text-muted-foreground" dir="auto">
            {pkg.local
              ? t('packageConnectors.addedHere')
              : madeHere
                ? t('packageConnectors.madeHere')
                : t('packageConnectors.from', {
                    source: pkg.publisher ?? pkg.registry,
                  })}
          </p>
        </div>
        <Badge variant="outline">
          {t('connectorConsent.version', { version: pkg.version })}
        </Badge>
      </div>
      <p className="line-clamp-2 text-sm text-muted-foreground">
        {connector.description}
      </p>
      <ServerFacts connector={connector} />
      {signIn.waiting && (
        <p className="text-xs text-muted-foreground">
          {t('serverStatus.signingIn')}
        </p>
      )}
      {signIn.error && (
        <p className="text-xs break-words text-destructive">
          {t('serverStatus.signInFailed')}: {signIn.error}
        </p>
      )}
      <div className="mt-auto flex flex-wrap justify-end gap-2">
        {pkg.signedIn === false && (
          <Button
            size="sm"
            disabled={signIn.waiting}
            onClick={() => void signIn.start()}
          >
            {t('serverStatus.signIn')}
          </Button>
        )}
        {pkg.local && (
          <Button size="sm" variant="outline" onClick={review}>
            {t('serverStatus.reviewTools')}
          </Button>
        )}
        {madeHere && (
          <Button size="sm" variant="outline" onClick={onPublish}>
            {t('packageConnectors.publish')}
          </Button>
        )}
        <AlertDialog>
          <AlertDialogTrigger asChild>
            <Button size="sm" variant="ghost" disabled={remove.isPending}>
              {t('packageConnectors.remove')}
            </Button>
          </AlertDialogTrigger>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>
                {t('packageConnectors.removeTitle', { name: connector.name })}
              </AlertDialogTitle>
              <AlertDialogDescription>
                {t('packageConnectors.removeBody')}
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel>{t('grants.keep')}</AlertDialogCancel>
              <AlertDialogAction
                onClick={() =>
                  remove.mutate(connector.id, {
                    onError: error =>
                      toast.error(t('packageConnectors.removeFailed'), {
                        description: String(error),
                      }),
                  })
                }
              >
                {t('packageConnectors.remove')}
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </div>
    </article>
  )
}

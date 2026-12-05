/**
 * The connector hub (`docs/developer/connector-hub.md`): grants, connectors
 * from the registries, and the calendar check (each account's drive and
 * calendar connect with it, in `useEmail`). Grants refetch on
 * `grants://changed`, the calendar check on `workspace://changed`, and
 * registry connectors on `connectors://changed`.
 */
import { useEffect, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { connectorsQueryKeys } from '@/hooks/useConnectors'
import { client } from '@/lib/client'
import { useClientMutation, useClientQuery } from '@/hooks/useClientQuery'
import type { Result } from '@/lib/tauri-bindings'
import { logger } from '@/lib/logger'
import { useDevicePoll } from './useDevicePoll'
import type {
  DeviceFlowState,
  GrantAccess,
  GrantInfo,
  GrantScope,
  McpServerInput,
  PublishConnectorInput,
  ScaffoldConnectorInput,
  WorkspaceStatus,
} from '@/lib/bindings'

export const hubKeys = {
  grants: ['connector-grants'] as const,
  workspace: ['workspace', 'status'] as const,
  registry: ['connectors', 'registry'] as const,
}

const EVENT_KEYS: Record<string, readonly (readonly string[])[]> = {
  'grants://changed': [hubKeys.grants],
  'workspace://changed': [hubKeys.workspace, hubKeys.grants],
  'connectors://changed': [hubKeys.registry],
}

function useHubEvents() {
  const queryClient = useQueryClient()
  useEffect(() => {
    const subscription = client.subscribe(event => {
      for (const queryKey of EVENT_KEYS[event.event] ?? []) {
        void queryClient.invalidateQueries({ queryKey })
      }
    })
    return () => subscription.unsubscribe()
  }, [queryClient])
}

/** Every grant, saved and this computer's */
export function useConnectorGrants() {
  useHubEvents()
  return useClientQuery(hubKeys.grants, () => client.listConnectorGrants())
}

export type GrantChange =
  | {
      kind: 'grant'
      agentId: string
      connectorId: string
      access: GrantAccess
      scope: GrantScope
    }
  | { kind: 'revoke'; grant: GrantInfo }
  /** Which mailboxes a mail grant covers (`[]`: every mailbox) */
  | { kind: 'mailboxes'; grant: GrantInfo; mailboxes: string[] }

export function useChangeGrant() {
  return useClientMutation(
    (change: GrantChange) => {
      switch (change.kind) {
        case 'grant':
          return client.grantConnectorAccess(
            change.agentId,
            change.connectorId,
            change.access,
            change.scope
          )
        case 'revoke':
          return client.revokeConnectorAccess(change.grant)
        case 'mailboxes':
          return client.setGrantMailboxes(change.grant, change.mailboxes)
      }
    },
    { invalidates: hubKeys.grants }
  )
}

/** The drives and calendars an account reads, and the calendar check */
export function useWorkspaceStatus() {
  useHubEvents()
  return useClientQuery(hubKeys.workspace, () => client.getWorkspaceStatus())
}

export function useWorkspaceAction() {
  const queryClient = useQueryClient()
  return useClientMutation(
    (
      action: { kind: 'check' } | { kind: 'interval'; minutes: number }
    ): Promise<Result<WorkspaceStatus, string>> => {
      switch (action.kind) {
        case 'check':
          return client.checkCalendarNow()
        case 'interval':
          return client.setCalendarInterval(action.minutes)
      }
    },
    {
      onSuccess: status => queryClient.setQueryData(hubKeys.workspace, status),
    }
  )
}

/** Connectors listed in the configured registries */
export function useRegistryConnectors() {
  useHubEvents()
  return useClientQuery(hubKeys.registry, () =>
    client.listRegistryConnectors(false)
  )
}

/** What installing one would mean, for the consent dialog */
export function useConnectorConsent(
  target: { registryUrl: string; connectorId: string } | null
) {
  return useClientQuery(
    [
      ...hubKeys.registry,
      'consent',
      target?.registryUrl ?? '',
      target?.connectorId ?? '',
    ],
    () =>
      client.getConnectorConsent(
        target?.registryUrl ?? '',
        target?.connectorId ?? ''
      ),
    { enabled: target !== null }
  )
}

export function useInstallRegistryConnector() {
  return useClientMutation(
    (input: {
      registryUrl: string
      connectorId: string
      apiKey: string | null
    }) =>
      client.installRegistryConnector(
        input.registryUrl,
        input.connectorId,
        input.apiKey
      ),
    { invalidates: connectorsQueryKeys.all }
  )
}

export function useRemoveConnector() {
  return useClientMutation((id: string) => client.removeConnector(id), {
    invalidates: connectorsQueryKeys.all,
  })
}

export function useScaffoldConnector() {
  return useClientMutation(
    (input: ScaffoldConnectorInput) => client.scaffoldConnector(input),
    { invalidates: connectorsQueryKeys.all }
  )
}

export function usePublishConnector() {
  return useClientMutation(
    (input: PublishConnectorInput) => client.publishConnector(input),
    { invalidates: connectorsQueryKeys.all }
  )
}

/** Add MCP server: start it once and list its tools (saves nothing) */
export function useCheckMcpServer() {
  return useClientMutation((input: McpServerInput) =>
    client.checkMcpServer(input)
  )
}

/** Add MCP server: save it with the confirmed tools (no grants) */
export function useAddMcpServer() {
  return useClientMutation(
    (input: McpServerInput) => client.addMcpServer(input),
    { invalidates: connectorsQueryKeys.all }
  )
}

export const foundServersKey = ['claude-code-servers'] as const

/** MCP servers in Claude Code's settings: names only, nothing runs */
export function useFoundServers(enabled: boolean) {
  return useClientQuery(foundServersKey, () => client.findClaudeMcpServers(), {
    enabled,
    // `offer` stays as it was when the view opened, so the offered list
    // doesn't vanish while the person looks at it
    refetchOnWindowFocus: false,
  })
}

/** The connectors view offered the found servers once (the button stays) */
export function useFoundServersOffered() {
  return useClientMutation(() => client.claudeMcpServersOffered())
}

/**
 * An HTTP MCP server's OAuth sign-in: opens the server's sign-in page and
 * asks the core once a second until the token is in the keyring.
 * `onSignedIn` runs once it is
 */
export function useMcpSignIn(id: string, onSignedIn: () => void) {
  const queryClient = useQueryClient()
  const [flow, setFlow] = useState<DeviceFlowState | null>(null)
  const [error, setError] = useState<string | null>(null)
  useDevicePoll({
    session: flow,
    delayMs: 1000,
    poll: () => client.pollMcpSignIn(id),
    onPolled: result => {
      if (result.status === 'error') {
        setFlow(null)
        setError(result.error)
        return null
      }
      if (result.data) {
        setFlow(null)
        void queryClient.invalidateQueries({
          queryKey: connectorsQueryKeys.all,
        })
        onSignedIn()
        return null
      }
      return 1000
    },
  })
  const start = async () => {
    setError(null)
    const result = await client.startMcpSignIn(id)
    if (result.status === 'error') {
      setError(result.error)
      return
    }
    setFlow(result.data)
    client
      .openExternal(result.data.verificationUri)
      .catch((cause: unknown) =>
        logger.warn('Could not open the sign-in page', { cause })
      )
  }
  return { waiting: flow !== null, error, start, cancel: () => setFlow(null) }
}

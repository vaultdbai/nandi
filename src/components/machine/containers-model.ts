import type { ContainerKind, ContainerRow } from '@/lib/bindings'

/** The words for a container: an i18n key and its values */
export interface ContainerLabel {
  key: string
  params: Record<string, string | number>
}

const LABEL_KEYS: Record<ContainerKind, string> = {
  sandbox: 'machine.containers.kind.sandbox',
  browser: 'machine.containers.kind.browser',
  port: 'machine.containers.kind.port',
  networkRelay: 'machine.containers.kind.networkRelay',
  gateway: 'machine.containers.kind.gateway',
  toolsInstall: 'machine.containers.kind.toolsInstall',
  other: 'machine.containers.kind.other',
}

/** What a container is, in plain words ("Agent X's browser") */
export function describeContainer(row: ContainerRow): ContainerLabel {
  return {
    key: LABEL_KEYS[row.kind],
    params: {
      agent: row.agentName ?? row.agentId ?? row.name,
      port: row.port ?? '',
      name: row.name,
    },
  }
}

/** How long it has run, in milliseconds (never negative) */
export function runningForMs(row: ContainerRow, nowMs: number): number {
  return Math.max(0, nowMs - row.startedAt * 1000)
}

/** The relay and the gateway are shown for information: no Stop */
export function canStop(row: ContainerRow): boolean {
  return !row.protected
}

/** Whether anything listed could be idle (a sandbox or a browser) */
export function hasStoppableIdle(rows: ContainerRow[]): boolean {
  return rows.some(row => row.kind === 'sandbox' || row.kind === 'browser')
}

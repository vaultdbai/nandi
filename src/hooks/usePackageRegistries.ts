/**
 * Settings › Package registries: the company's Docker registry, pip index
 * and npm registry (`settings.yaml` `package_registries:`). Each names a
 * Lock box entry, never a secret.
 */
import { client } from '@/lib/client'
import type { PackageRegistries, RegistryKind } from '@/lib/bindings'
import { useClientMutation, useClientQuery } from '@/hooks/useClientQuery'

export const packageRegistriesQueryKeys = {
  all: ['package-registries'] as const,
  host: ['package-registries', 'host'] as const,
}

/**
 * The registries this computer's own npm, pip and uv config names. Settings
 * is only an override of these.
 */
export function useHostRegistries() {
  return useClientQuery(packageRegistriesQueryKeys.host, () =>
    client.getHostRegistries()
  )
}

export function usePackageRegistries() {
  return useClientQuery(packageRegistriesQueryKeys.all, () =>
    client.getPackageRegistries()
  )
}

export function useSavePackageRegistries() {
  return useClientMutation(
    (registries: PackageRegistries) => client.setPackageRegistries(registries),
    { invalidates: packageRegistriesQueryKeys.all }
  )
}

/** The Test button: one registry, as an install would use it */
export function useTestRegistry() {
  return useClientMutation((kind: RegistryKind) => client.testRegistry(kind))
}

/**
 * "Move to Lock box": the token a host file holds for one registry goes into
 * a Lock box entry and Settings names it. The token never reaches the screen:
 * only the registry is named.
 */
export function useMoveToLockBox() {
  return useClientMutation(
    (kind: RegistryKind) => client.moveHostRegistryToLockBox(kind),
    { invalidates: packageRegistriesQueryKeys.all }
  )
}

/**
 * Settings › Package registries: the company's Docker registry, pip index
 * and npm registry (`settings.yaml` `package_registries:`). Each names a
 * Lock box entry, never a secret.
 */
import { client } from '@/lib/client'
import type { PackageRegistries } from '@/lib/bindings'
import { useClientMutation, useClientQuery } from '@/hooks/useClientQuery'

export const packageRegistriesQueryKeys = {
  all: ['package-registries'] as const,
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

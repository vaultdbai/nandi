/**
 * What people type or paste as a site, reduced to its host. The core does the
 * same (`services/domain/site_pattern.rs`): this is so a chip shows the
 * clean host. `*.example.com` means example.com and every name under it.
 */

const SCHEME = /^[a-z][a-z0-9+.-]*:\/\//i

/**
 * `https://user@Foo.google.com:8443/path?q=1` → `Foo.google.com:8443`. A
 * pasted address loses its scheme, user info, path, query and fragment;
 * anything else comes back trimmed.
 */
export function hostAndPort(raw: string): string {
  const text = raw.trim()
  const scheme = SCHEME.test(text)
  const rest = scheme ? text.replace(SCHEME, '') : text
  const authority = rest.split(/[/?#]/)[0] ?? ''
  // Only a pasted address carries user info; a bare `user@host` stays as typed
  return scheme ? (authority.split('@').at(-1) ?? '') : authority
}

/** `host:8443` → `host` (digits only after the colon) */
export function withoutPort(host: string): string {
  return host.replace(/^([^:[\]]+):\d+$/, '$1')
}

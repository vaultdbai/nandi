/**
 * "Report as tracker" and "Not a tracker?": a ready-made issue on the
 * registry that holds the tracker list. The person sees it in their browser
 * and sends it themselves. It names only the host and Nandi's version:
 * never the page, the agent or the run.
 */

export const TRACKER_ISSUES =
  'https://github.com/vaultdbai/nandi-registry/issues/new'

/** `tracker`: it should be on the list. `notTracker`: it shouldn't */
export type TrackerReport = 'tracker' | 'notTracker'

const LABEL = /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/

/** A plain host name (the app's rule for the list): `None` for anything else */
export function plainHost(host: string): string | null {
  const name = host.trim().toLowerCase().replace(/\.$/, '')
  if (name.length === 0 || name.length > 253) return null
  const labels = name.split('.')
  const lastLabel = labels[labels.length - 1] ?? ''
  if (labels.length < 2 || /^\d+$/.test(lastLabel)) return null
  return labels.every(label => LABEL.test(label)) ? name : null
}

/**
 * The issue's address, with the registry's tracker template filled in, or
 * `null` when `host` isn't a plain host name
 */
export function trackerIssueUrl(
  report: TrackerReport,
  host: string,
  version: string
): string | null {
  const name = plainHost(host)
  if (name === null) return null
  const title =
    report === 'tracker' ? `Tracker: ${name}` : `Not a tracker: ${name}`
  const params = new URLSearchParams({
    template: 'tracker.yml',
    title,
    report:
      report === 'tracker' ? 'Add it to the list' : 'Take it off the list',
    host: name,
    version,
  })
  return `${TRACKER_ISSUES}?${params.toString()}`
}

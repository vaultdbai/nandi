import { useTranslation } from 'react-i18next'
import { client } from '@/lib/client'
import { trackerIssueUrl, type TrackerReport } from '@/lib/tracker-report'

/**
 * A small link that opens a ready-made issue on the tracker list's registry
 * in the system browser. Only the host and Nandi's version go in it, and
 * the person sends it themselves. Nothing for a host that isn't a plain name.
 */
export function ReportTrackerLink({
  report,
  host,
}: {
  report: TrackerReport
  host: string
}) {
  const { t } = useTranslation()
  const url = trackerIssueUrl(report, host, __APP_VERSION__)
  if (url === null) return null
  const label =
    report === 'tracker' ? t('trackers.report') : t('trackers.notTracker')
  return (
    <button
      type="button"
      className="text-xs text-muted-foreground underline-offset-2 hover:text-foreground hover:underline"
      aria-label={t(
        report === 'tracker'
          ? 'trackers.reportLabel'
          : 'trackers.notTrackerLabel',
        { host }
      )}
      onClick={() => void client.openExternal(url)}
    >
      {label}
    </button>
  )
}

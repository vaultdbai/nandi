import { useTranslation } from 'react-i18next'
import { TriangleAlert } from 'lucide-react'
import type { AwsCall, AwsCallRow } from './aws-call-model'

/**
 * What a changing AWS call will do, on its approval card: the service,
 * action, region and resources, its parameters and headers as tables, and
 * a warning when nobody may be watching the run.
 */
export function AwsCallDetails({ call }: { call: AwsCall }) {
  const { t } = useTranslation()
  const facts: [string, string][] = [
    [t('approval.aws.service'), call.service],
    [t('approval.aws.action'), call.action],
    [t('approval.aws.region'), call.region],
  ]
  if (call.resource && call.resources.length < 2) {
    facts.push([t('approval.aws.resource'), call.resource])
  }
  return (
    <section
      aria-label={t('approval.aws.label')}
      data-testid="aws-call-details"
      className="space-y-3 text-xs"
    >
      {call.unattended && (
        <p
          role="note"
          className="flex items-start gap-2 rounded-md border border-warning/40 bg-warning/10 px-3 py-2 text-foreground"
        >
          <TriangleAlert
            aria-hidden
            className="mt-0.5 size-3.5 shrink-0 text-warning"
          />
          <span>
            {t('approval.aws.unattended')}
            {call.otherRuns.length > 0 && (
              <>
                {' '}
                {t('approval.aws.otherRuns', {
                  runs: call.otherRuns.join(', '),
                })}
              </>
            )}
          </span>
        </p>
      )}

      <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
        {facts.map(([label, value]) => (
          <div key={label} className="contents">
            <dt className="text-muted-foreground">{label}</dt>
            <dd dir="ltr" className="font-mono break-all text-foreground">
              {value}
            </dd>
          </div>
        ))}
      </dl>

      {call.resources.length > 1 && (
        <div className="space-y-1">
          <p className="text-muted-foreground">{t('approval.aws.resources')}</p>
          <ul dir="ltr" className="space-y-0.5 font-mono break-all">
            {call.resources.map(resource => (
              <li key={resource}>{resource}</li>
            ))}
          </ul>
        </div>
      )}

      <RowsTable
        title={t('approval.aws.params')}
        rows={call.params}
        empty={call.paramsText || t('approval.aws.noParams')}
      />
      {call.headers.length > 0 && (
        <RowsTable title={t('approval.aws.headers')} rows={call.headers} />
      )}

      <p className="text-muted-foreground">{t('approval.aws.once')}</p>
    </section>
  )
}

function RowsTable({
  title,
  rows,
  empty,
}: {
  title: string
  rows: AwsCallRow[]
  empty?: string
}) {
  const { t } = useTranslation()
  return (
    <div className="space-y-1">
      <p className="text-muted-foreground">{title}</p>
      {rows.length === 0 ? (
        <p dir="ltr" className="font-mono break-all text-foreground">
          {empty}
        </p>
      ) : (
        <div className="max-h-48 overflow-auto rounded-md border">
          <table dir="ltr" className="w-full border-collapse font-mono">
            <thead className="bg-muted/60 text-start text-muted-foreground">
              <tr>
                <th scope="col" className="px-2 py-1 text-start font-medium">
                  {t('approval.aws.name')}
                </th>
                <th scope="col" className="px-2 py-1 text-start font-medium">
                  {t('approval.aws.value')}
                </th>
              </tr>
            </thead>
            <tbody>
              {rows.map((row, index) => (
                <tr key={`${row.name}-${index}`} className="border-t">
                  <td className="px-2 py-1 align-top break-all">{row.name}</td>
                  <td className="px-2 py-1 align-top break-all text-foreground">
                    {row.value}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  )
}

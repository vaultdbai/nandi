import { ArrowRight } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { formatTokens } from '@/components/inbox/approval-model'
import type { SettingsChange } from './settings-change-model'

interface SettingsChangeDiffProps {
  change: SettingsChange
}

/**
 * The setting Nandi asks to change, on its approval card: each field with
 * what it is now and what it would become.
 */
export function SettingsChangeDiff({ change }: SettingsChangeDiffProps) {
  const { t } = useTranslation()
  const show = (value: string | number | null) =>
    value === null
      ? t('approval.settings.none')
      : typeof value === 'number'
        ? formatTokens(value)
        : value

  return (
    <div className="space-y-2">
      <dl
        data-testid="settings-change"
        className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-sm"
      >
        {change.fields.map(item => (
          <div key={item.field} className="contents">
            <dt className="text-xs font-medium text-muted-foreground">
              {t(`approval.settings.field.${item.field}`)}
            </dt>
            <dd className="flex min-w-0 flex-wrap items-center gap-x-2 text-start break-words text-foreground">
              <span className="text-muted-foreground line-through">
                {show(item.before)}
              </span>
              <ArrowRight
                aria-hidden
                className="size-3 shrink-0 text-muted-foreground rtl:rotate-180"
              />
              <span className="font-medium">{show(item.after)}</span>
            </dd>
          </div>
        ))}
      </dl>
      {change.reason && (
        <blockquote
          data-testid="settings-change-reason"
          className="border-s-2 border-border ps-3 text-xs text-muted-foreground"
        >
          <span className="font-medium">{t('approval.settings.reason')}: </span>
          {change.reason}
        </blockquote>
      )}
    </div>
  )
}

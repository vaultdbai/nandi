import { useTranslation } from 'react-i18next'

/** Screen-reader text for the shared UI parts, in the app's language */
export function SrCloseLabel() {
  const { t } = useTranslation()
  return <span className="sr-only">{t('common.close')}</span>
}

export function SrMoreLabel() {
  const { t } = useTranslation()
  return <span className="sr-only">{t('common.more')}</span>
}

import { openUrl } from '@tauri-apps/plugin-opener'
import { isDesktop } from '@/lib/client'
import { logger } from '@/lib/logger'

/**
 * Opens a page Nandi serves on this computer (an agent's open port or its
 * pages) in the person's browser: the system browser on the desktop, a new
 * tab in the web app. Only `http://127.0.0.1` addresses.
 */
export function openLocalPage(url: string) {
  if (!/^http:\/\/127\.0\.0\.1:\d+\//.test(url)) return
  if (!isDesktop()) {
    window.open(url, '_blank', 'noopener,noreferrer')
    return
  }
  openUrl(url).catch((error: unknown) => {
    logger.warn('Failed to open a local page', { error })
  })
}

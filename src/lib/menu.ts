/**
 * Application menu builder using Tauri's JavaScript API.
 *
 * This module creates native menus from JavaScript, enabling i18n support
 * through react-i18next. Menus are rebuilt when the language changes.
 */
import {
  Menu,
  MenuItem,
  Submenu,
  PredefinedMenuItem,
} from '@tauri-apps/api/menu'
import { message } from '@tauri-apps/plugin-dialog'
import { checkForUpdate, useUpdateStore } from '@/store/update-store'
import i18n from '@/i18n/config'
import { useUIStore } from '@/store/ui-store'
import { openSettings } from '@/lib/settings-nav'
import { logger } from '@/lib/logger'
import { notifications } from '@/lib/notifications'

const APP_NAME = 'Nandi'

/**
 * Build and set the application menu with translated labels.
 */
export async function buildAppMenu(): Promise<Menu> {
  const t = i18n.t.bind(i18n)

  try {
    // Build the main application submenu (appears as app name on macOS)
    const appSubmenu = await Submenu.new({
      text: APP_NAME,
      items: [
        await MenuItem.new({
          id: 'about',
          text: t('menu.about', { appName: APP_NAME }),
          action: handleAbout,
        }),
        await PredefinedMenuItem.new({ item: 'Separator' }),
        await MenuItem.new({
          id: 'check-updates',
          text: t('menu.checkForUpdates'),
          action: handleCheckForUpdates,
        }),
        await PredefinedMenuItem.new({ item: 'Separator' }),
        await MenuItem.new({
          id: 'preferences',
          text: t('menu.preferences'),
          accelerator: 'CmdOrCtrl+,',
          action: handleOpenPreferences,
        }),
        await MenuItem.new({
          id: 'switch-profile',
          text: t('menu.switchProfile'),
          action: handleSwitchProfile,
        }),
        await PredefinedMenuItem.new({ item: 'Separator' }),
        await PredefinedMenuItem.new({
          item: 'Hide',
          text: t('menu.hide', { appName: APP_NAME }),
        }),
        await PredefinedMenuItem.new({
          item: 'HideOthers',
          text: t('menu.hideOthers'),
        }),
        await PredefinedMenuItem.new({
          item: 'ShowAll',
          text: t('menu.showAll'),
        }),
        await PredefinedMenuItem.new({ item: 'Separator' }),
        await PredefinedMenuItem.new({
          item: 'Quit',
          text: t('menu.quit', { appName: APP_NAME }),
        }),
      ],
    })

    // Build the View submenu
    const viewSubmenu = await Submenu.new({
      text: t('menu.view'),
      items: [
        await MenuItem.new({
          id: 'toggle-left-sidebar',
          text: t('menu.toggleLeftSidebar'),
          accelerator: 'CmdOrCtrl+1',
          action: handleToggleLeftSidebar,
        }),
        await MenuItem.new({
          id: 'toggle-right-sidebar',
          text: t('menu.toggleRightSidebar'),
          accelerator: 'CmdOrCtrl+2',
          action: handleToggleRightSidebar,
        }),
      ],
    })

    // Build the complete menu
    const menu = await Menu.new({
      items: [appSubmenu, viewSubmenu],
    })

    // Set as the application menu
    await menu.setAsAppMenu()

    logger.info('Application menu built successfully')
    return menu
  } catch (error) {
    logger.error('Failed to build application menu', { error })
    throw error
  }
}

/**
 * Set up a listener to rebuild the menu when the language changes.
 * Returns an unsubscribe function for cleanup.
 */
export function setupMenuLanguageListener(): () => void {
  const handler = async () => {
    logger.info('Language changed, rebuilding menu')
    try {
      await buildAppMenu()
    } catch (error) {
      logger.error('Failed to rebuild menu on language change', { error })
    }
  }
  i18n.on('languageChanged', handler)
  return () => i18n.off('languageChanged', handler)
}

// Menu action handlers

function handleSwitchProfile(): void {
  logger.info('Switch profile menu item clicked')
  openSettings('profiles')
}

async function handleAbout(): Promise<void> {
  logger.info('About menu item clicked')
  await message(i18n.t('menu.aboutBody', { version: __APP_VERSION__ }), {
    title: i18n.t('menu.about', { appName: APP_NAME }),
    kind: 'info',
  })
}

async function handleCheckForUpdates(): Promise<void> {
  logger.info('Check for Updates menu item clicked')
  try {
    if (await checkForUpdate({ reportErrors: true })) {
      const { version } = useUpdateStore.getState()
      notifications.info(
        i18n.t('update.availableTitle'),
        i18n.t('update.availableBody', { version })
      )
    } else {
      notifications.success(
        i18n.t('update.upToDateTitle'),
        i18n.t('update.upToDateBody')
      )
    }
  } catch {
    notifications.error(
      i18n.t('update.checkFailedTitle'),
      i18n.t('update.checkFailedBody')
    )
  }
}

function handleOpenPreferences(): void {
  logger.info('Preferences menu item clicked')
  openSettings()
}

function handleToggleLeftSidebar(): void {
  logger.info('Toggle Left Sidebar menu item clicked')
  useUIStore.getState().toggleLeftSidebar()
}

function handleToggleRightSidebar(): void {
  logger.info('Toggle Right Sidebar menu item clicked')
  useUIStore.getState().toggleRightSidebar()
}

# Notifications

Simple notification system supporting both in-app toasts (Sonner) and native system notifications (Tauri).

## Quick Start

### Basic Usage

```typescript
import { notify, notifications } from '@/lib/notifications'

// Simple info toast
notify('File saved', 'Successfully saved to disk')

// Specific notification types
notifications.success('Success!', 'Operation completed')
notifications.error('Error', 'Something went wrong')
notifications.warning('Warning', 'Please check your input')
notifications.info('Info', 'Here is some information')

// Native system notification
notify('Update Available', 'Click to install', { native: true })
```

### Available Functions

| Function                            | Description                          |
| ----------------------------------- | ------------------------------------ |
| `notify(title, message?, options?)` | Send notification (toast or native)  |
| `notifications.success()`           | Success toast or native notification |
| `notifications.error()`             | Error toast or native notification   |
| `notifications.info()`              | Info toast or native notification    |
| `notifications.warning()`           | Warning toast or native notification |

## Configuration

### Toast Notifications (Sonner)

- **In-app**: Appear in bottom-right corner
- **Themed**: Automatically adapt to light/dark theme
- **Auto-dismiss**: Default behavior (can be customized)
- **Positioned**: Always visible within app window

### Native System Notifications

- **macOS**: Appear in Notification Center
- **Platform-aware**: Handled by OS notification system
- **Permissions**: Automatically request permission when needed
- **Fallback**: Falls back to toast if native notification fails

## Options

```typescript
interface NotificationOptions {
  type?: 'success' | 'error' | 'info' | 'warning' // Notification type
  native?: boolean // Use native notification
  duration?: number // Toast duration (ms, 0 = no auto-dismiss)
}
```

## Examples

### React Component Usage

```typescript
import { notifications } from '@/lib/notifications'

function SaveButton() {
  const handleSave = async () => {
    try {
      await saveFile()
      notifications.success('Saved', 'File saved successfully')
    } catch (error) {
      notifications.error('Save Failed', error.message)
    }
  }

  return <button onClick={handleSave}>Save</button>
}
```

### Command Palette Integration

The notification system includes test commands accessible via the command palette (Cmd+K):

- **Test Success Toast** - Show success toast
- **Test Error Toast** - Show error toast
- **Test Info Toast** - Show info toast
- **Test Warning Toast** - Show warning toast
- **Test Native Success Notification** - Show native notification
- **Test Native Info Notification** - Show native notification with details

### Advanced Usage

```typescript
// Custom duration (5 seconds)
notify('Long message', 'This will stay visible for 5 seconds', {
  duration: 5000,
})

// Persistent toast (no auto-dismiss)
notify('Important', 'This requires manual dismissal', {
  duration: 0,
})

// Native notification with fallback
try {
  await notify('System Alert', 'Check this out', { native: true })
} catch (error) {
  // Automatically falls back to toast notification
  console.log('Native notification failed, showed toast instead')
}
```

## Implementation Details

### Frontend (TypeScript)

- **Location**: `src/lib/notifications.ts`
- **Dependencies**: Sonner for toasts, Tauri API for native notifications
- **Error handling**: Automatic fallback from native to toast
- **Logging**: All notification actions are logged via logger utility

### Backend (Rust)

- **Command**: `send_native_notification`
- **Plugin**: `tauri-plugin-notification`
- **Platform support**: Desktop only (mobile shows error)
- **Logging**: Comprehensive logging of notification attempts

### Permissions

Native notifications require the `notification:default` permission in `src-tauri/capabilities/default.json`:

```json
{
  "permissions": ["notification:default"]
}
```

## Problems

A toast disappears. A failure the user must not miss (Docker is off, an image didn't download, a network wasn't created, a port is taken) goes into the **problems record** (`src-tauri/src/services/problems/`) instead. Inbox lists it with the real message, the help guide's fix and Try again.

- **One record, in memory, rebuilt each start.** Keyed by `source + code`. A problem has its message (secrets removed by `audit::redact_text`), a help topic (`help.topics.<id>`) when the fix is known, and a retry action when the step can be repeated.
- **Report one line per site, never change what the step returns.** `problems::report(Report::new(source, code, error).retry(...))` on failure, `problems::clear_source(source)` on success. `report_unless_known` for a failure another step already reported.
- **The words pick the known fix.** `ProblemCode::from_message` maps Docker's own text ("no space left", "address already in use", "error trying to connect") to a more specific code. A new known fix needs a code, a guide topic in `help/guide.json` and the text in every `locales/*.json` (`help.topics.<id>.title` and `.answer`).
- **Event.** `problems://changed` carries the whole list (newest first). The frontend subscribes in `useProblems`; list, dismiss and retry are `list_problems`, `dismiss_problem` and `retry_problem` (`rpc/problems.rs`).
- **Nandi reads it too.** `problems_list` (`services/problems/tool.rs`) returns each problem with the English text of its fix (`suggestions.rs` reads `locales/en.json`). It is read-only, listed in Nandi's `allowed-tools`, and refused in a run for someone else. The no-model help answer carries the problems (`services/help/mod.rs`, `with_problems`).
- **Sites reported so far:** image pull and build, both network creations, container start, the egress proxy, the web server, trigger scheduling (`trigger:<id>`, pruned by `keep_only`) and Docker start on open.
- **Never report an unreachable relay.** It is the calm "not connected" state (see `unavailable.rs`).

## Best Practices

1. **Choose the right type**: Use toast for in-app feedback, native for system-level alerts
2. **Keep messages concise**: Short titles and clear messages work best
3. **Use appropriate types**: Match notification type to the action result
4. **Handle errors**: The system includes automatic fallback handling
5. **Test both modes**: Use the command palette test commands to verify functionality

## Troubleshooting

### Native Notifications Not Working

1. **Check permissions**: Ensure notification permissions are granted in macOS System Preferences
2. **Check console**: Look for permission request dialogs or error messages
3. **Test fallback**: Native notifications automatically fall back to toasts on failure
4. **Development mode**: Notifications work in both dev and production builds

### Toast Notifications Not Appearing

1. **Check Toaster component**: Ensure `<Toaster />` is rendered in MainWindow
2. **Check theme**: Toasts should adapt to current theme automatically
3. **Check positioning**: Default position is bottom-right

### Command Palette Tests

Use the built-in test commands to verify both toast and native notifications are working correctly:

1. Open command palette (Cmd+K)
2. Search for "notification" or "toast"
3. Run test commands to verify functionality

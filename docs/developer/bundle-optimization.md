# Bundle Optimization

Bundle size optimization for Tauri React applications.

## Built-in Optimizations

This app includes several optimizations out of the box:

### Rust Binary (20-30% size reduction)

**File**: `src-tauri/Cargo.toml`

```toml
[profile.release]
codegen-units = 1     # Better LLVM optimization
lto = true            # Link-time optimizations
opt-level = "s"       # Optimize for size
panic = "abort"       # No panic unwinding code
strip = true          # Remove debug symbols
```

### Dev Build Debug Info

`[profile.dev]` sets `debug = "line-tables-only"` in `src-tauri/Cargo.toml`. With full debug info, `libnandi_lib.rlib` grew to 4.34 GB, over the 4 GiB that the Windows `link.exe` can read, and the dev build failed to link. Backtraces and line numbers still work. A debugger can't show local variables. For full debug info on your machine, set `CARGO_PROFILE_DEV_DEBUG=full`.

### Tauri Build

**File**: `src-tauri/tauri.conf.json`

```json
{
  "build": {
    "removeUnusedCommands": true
  }
}
```

Removes Tauri commands not called from your frontend.

## Analyzing Bundle Size

```bash
pnpm run build:analyze   # Build and analyze

# Manual analysis
pnpm run build
du -sh dist/*           # Check output sizes
ls -lah dist/assets/    # Examine chunks
```

## When to Optimize Further

The built-in optimizations are sufficient for most apps. Consider more when:

- Built app > 10MB
- Initial load > 3 seconds
- Large dependencies you don't fully use

## Tree Shaking

### Import Optimization

```typescript
// ❌ Imports entire library
import * as icons from 'lucide-react'

// ✅ Import only what you need
import { Search, Settings, User } from 'lucide-react'

// ❌ Full lodash
import _ from 'lodash'

// ✅ Specific functions
import { debounce } from 'lodash-es'
```

### Date Libraries

```typescript
// ✅ Tree-shakeable imports
import { format } from 'date-fns/format'
import { parseISO } from 'date-fns/parseISO'

// Or use native API
new Intl.DateTimeFormat('en-US').format(date)
```

## Code Splitting

For apps with multiple routes/features:

```typescript
import { lazy, Suspense } from 'react'

const Dashboard = lazy(() => import('./Dashboard'))
const Settings = lazy(() => import('./Settings'))

// In component
<Suspense fallback={<div>Loading...</div>}>
  <Dashboard />
</Suspense>
```

### Manual Chunking (Advanced)

```typescript
// vite.config.ts
export default defineConfig({
  build: {
    rollupOptions: {
      output: {
        manualChunks: {
          vendor: ['react', 'react-dom'],
          ui: ['@radix-ui/react-dialog', '@radix-ui/react-dropdown-menu'],
        },
      },
    },
  },
})
```

## Tauri-Specific Optimizations

### Remove Unused Plugins

```toml
# src-tauri/Cargo.toml - Comment out unused plugins
[dependencies]
# tauri-plugin-fs = "2"        # Remove if not used
```

### Minimize Capabilities

Only include permissions you use in `src-tauri/capabilities/desktop.json`.

## Common Issues

| Issue                    | Solution                                          |
| ------------------------ | ------------------------------------------------- |
| Large initial bundle     | Implement code splitting                          |
| Duplicate dependencies   | `pnpm why react` then `pnpm dedupe`               |
| Unused shadcn components | Remove from `src/components/ui/`                  |
| Heavy date library       | Use `date-fns` with tree shaking or native `Intl` |

## Measuring Impact

```bash
# Rust binary size
cd src-tauri && cargo build --release
ls -lah target/release/nandi

# Frontend bundle
pnpm run build && du -sh dist/
```

**Remember**: Measure before optimizing. Don't over-optimize prematurely.

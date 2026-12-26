import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen } from '@/test/test-utils'
import { commands } from '@/lib/tauri-bindings'
import type { LocalImage } from '@/lib/bindings'
import { AgentImageChooser } from './AgentImageChooser'

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands

const local: LocalImage[] = [
  {
    reference: 'corp/ml:3.11',
    sizeBytes: 900_000_000,
    created: 2,
    nandiReady: false,
  },
]

describe('AgentImageChooser: an unfinished choice', () => {
  const saved: Commands = {}
  beforeEach(() => {
    saved.listLocalImages = mocked.listLocalImages
    mocked.listLocalImages = vi.fn(async () => ({
      status: 'ok' as const,
      data: local,
    }))
  })
  afterEach(() => {
    mocked.listLocalImages = saved.listLocalImages
  })

  const setup = () => {
    const onChange = vi.fn()
    const onIncompleteChange = vi.fn()
    render(
      <AgentImageChooser
        idPrefix="t"
        value={{ image: '', baseImage: '' }}
        onChange={onChange}
        onIncompleteChange={onIncompleteChange}
      />
    )
    return { onChange, onIncompleteChange }
  }

  it('says a local image choice with none picked is unfinished', async () => {
    const user = userEvent.setup()
    const { onIncompleteChange } = setup()
    await user.click(screen.getByRole('radio', { name: /on this computer/ }))
    expect(onIncompleteChange).toHaveBeenLastCalledWith(true, 'local')
    await user.click(screen.getByRole('radio', { name: /^Nandi's image/ }))
    expect(onIncompleteChange).toHaveBeenLastCalledWith(false, 'default')
  })

  it('says a typed image is unfinished until Use this image', async () => {
    const user = userEvent.setup()
    const { onChange, onIncompleteChange } = setup()
    await user.click(screen.getByRole('radio', { name: /Your own image/ }))
    expect(onIncompleteChange).toHaveBeenLastCalledWith(true, 'own')
    await user.type(
      screen.getByRole('textbox', { name: /Your own image/ }),
      'corp/other:1'
    )
    expect(onIncompleteChange).toHaveBeenLastCalledWith(true, 'own')
    expect(onChange).not.toHaveBeenCalled()
  })
})

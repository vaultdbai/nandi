import { fireEvent, render, screen } from '@testing-library/react'
import { beforeEach, describe, expect, it } from 'vitest'
import { useNavigationStore } from '@/store/navigation-store'
import { RequestCard } from './RequestCard'

describe('RequestCard', () => {
  beforeEach(() => useNavigationStore.getState().navigate({ kind: 'nandi' }))

  it('links to the Request page', () => {
    render(<RequestCard requestId="req-1" />)
    fireEvent.click(screen.getByRole('button'))
    expect(useNavigationStore.getState().current).toMatchObject({
      kind: 'request',
      requestId: 'req-1',
    })
  })
})

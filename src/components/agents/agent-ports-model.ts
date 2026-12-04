/**
 * The container ports an agent opens on this computer (`ports:` in
 * agent.md), as the person types them: "3000, 8080". Mirrors
 * `domain::agent::container_ports`: each 1 to 65535, no duplicates, at
 * most five. Nandi opens each on 127.0.0.1 only.
 */

export const MAX_PORTS = 5

export interface ParsedPorts {
  ports: number[]
  /** An `agentPage.ports.errors.*` key, or null */
  error: string | null
}

/** "3000, 8080" (commas or spaces) as ports, or what is wrong */
export function parsePorts(text: string): ParsedPorts {
  const parts = text
    .split(/[\s,]+/)
    .map(part => part.trim())
    .filter(Boolean)
  const ports: number[] = []
  for (const part of parts) {
    const port = /^\d+$/.test(part) ? Number(part) : NaN
    if (!Number.isInteger(port) || port < 1 || port > 65_535)
      return { ports, error: 'agentPage.ports.errors.range' }
    if (ports.includes(port))
      return { ports, error: 'agentPage.ports.errors.duplicate' }
    ports.push(port)
  }
  if (ports.length > MAX_PORTS)
    return { ports, error: 'agentPage.ports.errors.tooMany' }
  return { ports, error: null }
}

/** Ports as the field shows them */
export function formatPorts(ports: readonly number[]): string {
  return ports.join(', ')
}

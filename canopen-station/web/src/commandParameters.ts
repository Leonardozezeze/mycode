export function parseNodeId(input: string): number | null {
  const text = input.trim()
  const value = /^0x[\da-f]{1,2}$/i.test(text) ? Number.parseInt(text.slice(2), 16)
    : /^\d+$/.test(text) ? Number(text) : Number.NaN
  return Number.isInteger(value) && value >= 1 && value <= 127 ? value : null
}

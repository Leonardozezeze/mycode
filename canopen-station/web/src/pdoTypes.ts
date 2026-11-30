export const PDO_TYPES: Record<number, { name: string; widths: number[] }> = {
  1: { name: 'BOOLEAN', widths: [1, 8] },
  2: { name: 'INTEGER8', widths: [8] },
  3: { name: 'INTEGER16', widths: [16] },
  4: { name: 'INTEGER32', widths: [32] },
  5: { name: 'UNSIGNED8', widths: [8] },
  6: { name: 'UNSIGNED16', widths: [16] },
  7: { name: 'UNSIGNED32', widths: [32] },
  8: { name: 'REAL32', widths: [32] },
  0x11: { name: 'REAL64', widths: [64] },
  0x15: { name: 'INTEGER64', widths: [64] },
  0x1b: { name: 'UNSIGNED64', widths: [64] },
}

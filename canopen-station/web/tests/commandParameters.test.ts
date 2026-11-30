import { expect, test } from 'bun:test'
import { parseNodeId } from '../src/commandParameters'

test('parses valid decimal and hexadecimal CANopen node IDs', () => {
  expect(parseNodeId('16')).toBe(16)
  expect(parseNodeId(' 0x10 ')).toBe(16)
  expect(parseNodeId('0X7F')).toBe(127)
})

test('rejects invalid CANopen node IDs', () => {
  for (const value of ['', '0', '128', '-1', '0x80', '1.5', 'abc']) {
    expect(parseNodeId(value)).toBeNull()
  }
})

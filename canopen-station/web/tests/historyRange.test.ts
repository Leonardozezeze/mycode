import { expect, test } from 'bun:test'
import { parseHistoryRange } from '../src/historyRange'

test('accepts the rounded end time shown in the history view', () => {
  expect(parseHistoryRange('1.25', '12.35', 12.3456)).toEqual([1.25, 12.3456])
})

test('accepts reversed inputs in the same recording', () => {
  expect(parseHistoryRange('5', '2', 12)).toEqual([2, 5])
})

test('allows the full range of a recording with a single sample', () => {
  expect(parseHistoryRange('0', '0', 0)).toEqual([0, 0])
})

test('rejects empty, invalid or out-of-range input', () => {
  expect(() => parseHistoryRange('', '5', 12)).toThrow('请输入有效的起点和终点')
  expect(() => parseHistoryRange('0', 'abc', 12)).toThrow('请输入有效的起点和终点')
  expect(() => parseHistoryRange('15', '20', 12)).toThrow('所填区间超出了录制会话的范围')
})

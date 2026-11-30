export type TimeRange = [from: number, to: number]

export function parseHistoryRange(fromText: string, toText: string, duration: number): TimeRange {
  const from = Number(fromText)
  const to = Number(toText)
  if (!fromText.trim() || !toText.trim() || !Number.isFinite(from) || !Number.isFinite(to)) {
    throw new Error('请输入有效的起点和终点（秒）。')
  }

  const start = Math.max(0, Math.min(from, to))
  const end = Math.min(duration, Math.max(from, to))
  if (end < start) throw new Error('所填区间超出了录制会话的范围。')
  return [start, end]
}

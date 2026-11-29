export const NMT_MODES = [
  [1, '启动节点'],
  [2, '停止节点'],
  [128, '进入预运行'],
  [129, '复位节点'],
  [130, '复位通信'],
] as const

export function nmtLabel(command: number) {
  return NMT_MODES.find(([code]) => code === command)?.[1] ?? `NMT ${command}`
}

import { useEffect, useId, useRef, useState } from 'react'
import uPlot from 'uplot'
import 'uplot/dist/uPlot.min.css'

import { ActionButton } from './Controls'
import { formatDuration } from './time'

export interface CurveSpec {
  id: string
  label: string
  color: string
  unit?: string
  /** 光标读数的小数位，省略按 2 位。 */
  decimals?: number
}

interface ChartProps {
  curves: CurveSpec[]
  xs: number[]
  ys: (number | null)[][]
  windowSeconds?: number
  timeRange?: [number, number]
  historyGaps?: [number, number][][]
  onSelectRange?: (from: number, to: number) => void
  height?: number
  yMin?: number
  yMax?: number
  /** 按当前可见时间窗内的数据实时贴合 Y 轴；优先于 yMin/yMax。 */
  autoY?: boolean
  /** 读数栏左侧的运行时长（已格式化）。 */
  runtime?: string
  /** A/B 测量模式：在波形上依次点击取两点。 */
  measure?: boolean
}

/**
 * uPlot 流式曲线。
 *
 * 两条纪律：
 * 1. **只有曲线定义变化时才重建图表**，数据更新一律走 setData。
 *    每帧重建会把浏览器拖死，这是流式图表最常见的性能错误。
 * 2. 实时曲线按空值断开。历史曲线按服务端识别的失效区间断开。
 */
export function Chart({ curves, xs, ys, windowSeconds = 30, timeRange, historyGaps, onSelectRange, height = 340, yMin, yMax, autoY = false, runtime, measure = false }: ChartProps) {
  const host = useRef<HTMLDivElement | null>(null)
  const plot = useRef<uPlot | null>(null)
  const lastWidth = useRef(0)
  const selection = useRef(onSelectRange)
  const gapsRef = useRef(historyGaps)
  const readoutId = useId()
  const [cursor, setCursor] = useState<number | null>(null)
  const [hiddenCurves, setHiddenCurves] = useState(() => new Set<string>())
  // A/B 点存的是 x 轴秒数而不是数组下标：滚动窗口会裁掉旧点，下标会漂。
  const [marks, setMarks] = useState<{ a: number | null; b: number | null }>({ a: null, b: null })
  const marksRef = useRef(marks)
  const xsRef = useRef(xs)
  const measureRef = useRef(measure)
  marksRef.current = marks
  xsRef.current = xs
  measureRef.current = measure
  gapsRef.current = historyGaps
  const historical = timeRange !== undefined
  const selectable = onSelectRange !== undefined

  useEffect(() => {
    selection.current = onSelectRange
  }, [onSelectRange])
  // 用序列化后的定义当依赖，避免每次渲染都重建，同时颜色/名称变化仍能感知。
  const curveKey = JSON.stringify(curves.map(({ id, label, color, unit }) => [id, label, color, unit]))

  useEffect(() => {
    const el = host.current
    if (!el || curves.length === 0) return

    const width = el.clientWidth || 800
    lastWidth.current = width

    const theme = getComputedStyle(el)
    const axisColor = theme.getPropertyValue('--text-dim').trim()
    const gridColor = theme.getPropertyValue('--chart-grid').trim()
    const opts: uPlot.Options = {
      width,
      height,
      padding: [10, 14, 2, 2],
      cursor: { drag: { x: selectable, y: false, setScale: false } },
      hooks: {
        setCursor: [(chart) => {
          const index = typeof chart.cursor.idx === 'number' ? chart.cursor.idx : null
          // 鼠标移动很频繁，只有落到另一条采样上才触发 React 重渲染。
          setCursor((previous) => (previous === index ? previous : index))
        }],
        setSelect: [(chart) => {
          if (chart.select.width < 8) return
          selection.current?.(
            chart.posToVal(chart.select.left, 'x'),
            chart.posToVal(chart.select.left + chart.select.width, 'x'),
          )
          chart.setSelect({ left: 0, top: 0, width: 0, height: 0 }, false)
        }],
        // A/B 竖线画在数据上面；标记存的是 x 秒数，滚动窗口裁数据也不会漂。
        draw: [(chart) => {
          if (!measureRef.current) return
          const { ctx, bbox } = chart
          const current = marksRef.current
          const lines: [string, number | null, string][] = [
            ['A', current.a, '#ffb454'],
            ['B', current.b, '#4aa3ff'],
          ]
          ctx.save()
          ctx.font = '11px system-ui, sans-serif'
          ctx.setLineDash([4, 4])
          ctx.lineWidth = 1
          for (const [label, at, color] of lines) {
            if (at == null) continue
            const x = Math.round(chart.valToPos(at, 'x', true))
            if (!Number.isFinite(x) || x < bbox.left || x > bbox.left + bbox.width) continue
            ctx.strokeStyle = color
            ctx.fillStyle = color
            ctx.beginPath()
            ctx.moveTo(x, bbox.top)
            ctx.lineTo(x, bbox.top + bbox.height)
            ctx.stroke()
            ctx.fillText(label, x + 4, bbox.top + 12)
          }
          ctx.restore()
        }],
        ready: [(chart) => {
          chart.over.addEventListener('click', (event) => {
            if (!measureRef.current) return
            // 优先吸附到最近的原始采样，和旧工具的测量手感一致。
            const index = chart.cursor.idx
            const list = xsRef.current
            const at = typeof index === 'number' && index >= 0 && index < list.length
              ? list[index]
              : chart.posToVal(event.clientX - chart.over.getBoundingClientRect().left, 'x')
            if (!Number.isFinite(at)) return
            // 第一次点 A，第二次点 B，第三次重新从 A 开始。
            setMarks((previous) => previous.a == null || previous.b != null
              ? { a: at, b: null }
              : { ...previous, b: at })
          })
        }],
      },
      legend: { show: false },
      scales: {
        x: { time: false },
        y: { range: !autoY && yMin !== undefined && yMax !== undefined ? [yMin, yMax] : undefined },
      },
      axes: [
        {
          stroke: axisColor,
          grid: { stroke: gridColor },
          label: historical ? '秒（会话开始后）' : '秒（本次连接）',
          labelFont: '11px system-ui, sans-serif',
          labelGap: 6,
        },
        { stroke: axisColor, grid: { stroke: gridColor } },
      ],
      series: [
        {},
        ...curves.map((c) => ({
          label: c.unit ? `${c.label}（${c.unit}）` : c.label,
          stroke: c.color,
          show: !hiddenCurves.has(c.id),
          width: 1.5,
          gaps: (chart: uPlot, series: number, _first: number, _last: number, nullGaps: uPlot.Series.Gaps): uPlot.Series.Gaps => historical
            ? (gapsRef.current?.[series - 1] ?? []).map(([from, to]) =>
              [chart.valToPos(from, 'x', true), chart.valToPos(to, 'x', true)])
            : nullGaps,
          points: { show: false },
        })),
      ],
    }

    plot.current = new uPlot(opts, [xs, ...curves.map((_, i) => ys[i] ?? [])] as uPlot.AlignedData, el)

    const observer = new ResizeObserver(() => {
      const w = el.clientWidth
      if (w > 0 && plot.current && Math.abs(w - lastWidth.current) > 1) {
        lastWidth.current = w
        plot.current.setSize({ width: w, height })
      }
    })
    observer.observe(el)

    return () => {
      observer.disconnect()
      plot.current?.destroy()
      plot.current = null
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [curveKey, height, yMin, yMax, autoY, historical, selectable])

  useEffect(() => {
    const chart = plot.current
    if (!chart) return

    const right = Math.max(windowSeconds, xs[xs.length - 1] ?? 0)
    const min = timeRange?.[0] ?? right - windowSeconds
    const end = timeRange?.[1] ?? right
    const visibleRows = autoY && hiddenCurves.size
      ? ys.filter((_, i) => !hiddenCurves.has(curves[i].id))
      : ys
    const yRange = autoY ? autoRange(visibleRows, xs, min, end) : null
    chart.batch(() => {
      chart.setData([xs, ...curves.map((_, i) => ys[i] ?? [])] as uPlot.AlignedData, false)
      curves.forEach((curve, i) => {
        const show = !hiddenCurves.has(curve.id)
        if (chart.series[i + 1].show !== show) chart.setSeries(i + 1, { show }, false)
      })
      chart.setScale('x', { min, max: end === min ? min + 1 : end })
      if (yRange) chart.setScale('y', yRange)
    })
  }, [xs, ys, curves, windowSeconds, timeRange, autoY, historyGaps, hiddenCurves])

  // 标记变化或切换测量模式时，uPlot 不会自己重画。
  useEffect(() => {
    plot.current?.redraw()
  }, [marks, measure])

  useEffect(() => {
    if (!measure) setMarks({ a: null, b: null })
  }, [measure])

  const index = cursor !== null && cursor >= 0 && cursor < xs.length ? cursor : xs.length - 1
  const at = index >= 0 ? xs[index] : undefined
  const aIndex = marks.a != null ? nearestIndex(xs, marks.a) : -1
  const bIndex = marks.b != null ? nearestIndex(xs, marks.b) : -1

  function toggleCurve(id: string) {
    setHiddenCurves((previous) => {
      const next = new Set(previous)
      if (!next.delete(id)) next.add(id)
      return next
    })
  }

  return (
    <div className="chart-block">
      <div className="chart-legend" role="group" aria-label="曲线显示">
        {curves.map((curve, i) => {
          const value = index >= 0 ? ys[i]?.[index] : null
          return (
            <button type="button" className="legend-button" key={curve.id}
              aria-pressed={!hiddenCurves.has(curve.id)}
              aria-label={curve.label}
              aria-describedby={`${readoutId}-${i}`}
              onClick={() => toggleCurve(curve.id)}>
              <span className="legend-line" style={{ color: curve.color }} aria-hidden="true" />
              <span className="legend-label">{curve.label}</span>
              <strong id={`${readoutId}-${i}`}>
                {value == null || !Number.isFinite(value)
                  ? '—'
                  : `${value.toFixed(curve.decimals ?? 2)}${unitSuffix(curve.unit)}`}
              </strong>
            </button>
          )
        })}
      </div>
      <div ref={host} className="chart-host" style={{ height }} />
      {(runtime || at !== undefined) && (
        <div className="chart-readout">
          {runtime && <span>运行 {runtime}</span>}
          {at !== undefined && <span>{cursor !== null ? '光标' : '最新'} {formatDuration(at)}</span>}
        </div>
      )}
      {measure && marks.a != null && (
        <div className="chart-measure">
          <span>A {formatDuration(marks.a)}</span>
          {marks.b != null && <span>B {formatDuration(marks.b)}</span>}
          {marks.b != null && <span>Δ {Math.abs(marks.b - marks.a).toFixed(2)} s</span>}
          {marks.b != null && curves.map((curve, i) => {
            const from = aIndex >= 0 ? ys[i]?.[aIndex] : null
            const to = bIndex >= 0 ? ys[i]?.[bIndex] : null
            const delta = from != null && to != null && Number.isFinite(from) && Number.isFinite(to)
              ? to - from
              : null
            return (
              <span className="chart-readout-item" key={curve.id}>
                <i style={{ background: curve.color }} />
                {curve.label} Δ{' '}
                <strong>
                  {delta == null
                    ? '--'
                    : `${delta.toFixed(curve.decimals ?? 2)}${unitSuffix(curve.unit)}`}
                </strong>
              </span>
            )
          })}
          <ActionButton icon="close" onClick={() => setMarks({ a: null, b: null })}>清除 A/B</ActionButton>
        </div>
      )}
    </div>
  )
}

/** 距目标最近的一条采样；目标已经滚出保留窗口时返回 -1。 */
function nearestIndex(xs: number[], target: number): number {
  if (xs.length === 0 || target < xs[0] || target > xs[xs.length - 1]) return -1
  let low = 0
  let high = xs.length - 1
  while (low < high) {
    const mid = (low + high) >> 1
    if (xs[mid] < target) low = mid + 1
    else high = mid
  }
  const next = low > 0 && Math.abs(xs[low - 1] - target) < Math.abs(xs[low] - target) ? low - 1 : low
  return next
}

// `%` 紧贴数值，其他单位留一个空格（1.83%、1500 rpm）。
function unitSuffix(unit?: string) {
  if (!unit) return ''
  return unit === '%' ? '%' : ` ${unit}`
}

/**
 * 当前可见时间窗内的 Y 轴范围。
 *
 * 只统计窗口内的有限值，窗口外的旧尖峰不参与，否则量程会被它们长期撑大。
 * 上下各留 8%；完全平直时按数值大小给一个最小留白，避免压成一条线。
 */
function autoRange(ys: (number | null)[][], xs: number[], from: number, to: number) {
  let lo = Infinity
  let hi = -Infinity
  for (let i = 0; i < xs.length; i += 1) {
    const x = xs[i]
    if (x < from || x > to) continue
    for (const row of ys) {
      const value = row[i]
      if (value != null && Number.isFinite(value)) {
        if (value < lo) lo = value
        if (value > hi) hi = value
      }
    }
  }
  if (lo > hi) return null
  const span = hi - lo
  const pad = span > 0 ? span * 0.08 : Math.max(Math.abs(hi) * 0.1, 0.5)
  return { min: lo - pad, max: hi + pad }
}

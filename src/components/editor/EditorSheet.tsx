import { useEffect, useImperativeHandle, useLayoutEffect, useRef, useState, type Ref } from 'react'
import {
  boxBetween, cropOf, font, highlightWidths, lineHeight, paint, textSizes, widths,
  type Op, type Point, type Tool
} from './paint'

export type SheetHandle = {
  /** Ends the text or stroke in progress and keeps it. */
  finish: () => void
  /** Drops a stroke in progress. False if there was none. */
  cancel: () => boolean
}

type Props = {
  ref: Ref<SheetHandle>
  picture: ImageBitmap
  ops: Op[]
  tool: Tool | null
  color: string
  level: number
  onAdd: (op: Op) => void
  /** Whether there is something that `finish` would keep. */
  onPending: (pending: boolean) => void
}

/** The picture as it will be saved, and the mouse on it. Only what is visible is drawn. */
export function EditorSheet({ ref, picture, ops, tool, color, level, onAdd, onPending }: Props) {
  const frame = useRef<HTMLDivElement>(null)
  const sheet = useRef<HTMLDivElement>(null)
  const canvas = useRef<HTMLCanvasElement>(null)
  const box = useRef<HTMLTextAreaElement>(null)
  // CSS pixels for one pixel of the picture: one screen pixel at most.
  const [scale, setScale] = useState(1)
  const [text, setText] = useState<Point | null>(null)
  const [typed, setTyped] = useState('')
  const drag = useRef<{ start: Point; op: Op; pointer: number; x: number; y: number } | null>(null)
  const crop = cropOf(ops, picture.width, picture.height)

  const repaint = () => {
    const outer = frame.current, inner = sheet.current, target = canvas.current
    if (!outer || !inner || !target) return
    const dpr = window.devicePixelRatio
    const view = outer.getBoundingClientRect(), whole = inner.getBoundingClientRect()
    // On whole screen pixels of the sheet.
    const left = Math.floor(Math.max(0, view.left - whole.left) * dpr)
    const top = Math.floor(Math.max(0, view.top - whole.top) * dpr)
    const right = Math.ceil(Math.min(whole.width, view.right - whole.left) * dpr)
    const bottom = Math.ceil(Math.min(whole.height, view.bottom - whole.top) * dpr)
    if (right <= left || bottom <= top) return
    if (target.width !== right - left || target.height !== bottom - top) {
      target.width = right - left
      target.height = bottom - top
    }
    Object.assign(target.style, { left: `${left / dpr}px`, top: `${top / dpr}px`, width: `${target.width / dpr}px`, height: `${target.height / dpr}px` })
    const context = target.getContext('2d')
    if (!context) return
    const zoom = scale * dpr
    context.setTransform(1, 0, 0, 1, 0, 0)
    context.clearRect(0, 0, target.width, target.height)
    context.setTransform(zoom, 0, 0, zoom, -left - crop.x * zoom, -top - crop.y * zoom)
    context.imageSmoothingQuality = 'high'
    const x = Math.max(0, Math.floor(crop.x + left / zoom))
    const y = Math.max(0, Math.floor(crop.y + top / zoom))
    const area = {
      x, y,
      width: Math.min(crop.x + crop.width, Math.ceil(crop.x + right / zoom)) - x,
      height: Math.min(crop.y + crop.height, Math.ceil(crop.y + bottom / zoom)) - y
    }
    if (area.width <= 0 || area.height <= 0) return
    const active = drag.current?.op
    paint(context, picture, area, active && active.tool !== 'crop' ? [...ops, active] : ops)
    if (active?.tool === 'crop') {
      const { box: keep } = active
      context.fillStyle = 'rgba(8,9,15,.55)'
      context.beginPath()
      context.rect(crop.x, crop.y, crop.width, crop.height)
      context.rect(keep.x, keep.y, keep.width, keep.height)
      context.fill('evenodd')
      context.strokeStyle = '#978cff'
      context.lineWidth = 2 / scale
      context.strokeRect(keep.x, keep.y, keep.width, keep.height)
    }
  }
  const painter = useRef(repaint)
  painter.current = repaint

  const measure = () => {
    const width = frame.current?.clientWidth
    if (width) setScale(Math.min(1 / window.devicePixelRatio, width / crop.width))
    painter.current()
  }
  const measurer = useRef(measure)
  measurer.current = measure
  useLayoutEffect(() => { measurer.current() })
  useEffect(() => {
    const changed = () => measurer.current()
    const observer = new ResizeObserver(changed)
    observer.observe(frame.current!)
    window.addEventListener('resize', changed)
    // The display scale can change without the window or the frame changing.
    let query: MediaQueryList
    const scaled = () => { watch(); changed() }
    const watch = () => {
      query = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`)
      query.addEventListener('change', scaled, { once: true })
    }
    watch()
    return () => { observer.disconnect(); window.removeEventListener('resize', changed); query.removeEventListener('change', scaled) }
  }, [])

  const pointAt = (clientX: number, clientY: number): Point => {
    const whole = sheet.current!.getBoundingClientRect()
    const within = (value: number, from: number, length: number) => Math.min(Math.max(value, from), from + length)
    return {
      x: within(crop.x + (clientX - whole.left) / scale, crop.x, crop.width),
      y: within(crop.y + (clientY - whole.top) / scale, crop.y, crop.height)
    }
  }

  const stretch = () => {
    const active = drag.current
    if (!active) return
    const point = pointAt(active.x, active.y)
    const op = active.op
    if (op.tool === 'pen' || op.tool === 'highlight') {
      const last = op.points[op.points.length - 1]
      if (last.x !== point.x || last.y !== point.y) op.points.push(point)
    } else if (op.tool === 'arrow' || op.tool === 'rect') op.to = point
    else if (op.tool === 'crop' || op.tool === 'hide') op.box = boxBetween(active.start, point)
    painter.current()
  }

  const endDrag = (keep: boolean) => {
    const active = drag.current
    if (!active) return false
    drag.current = null
    const op = active.op
    const empty = op.tool === 'crop' ? op.box.width < 4 || op.box.height < 4
      : op.tool === 'hide' ? !op.box.width || !op.box.height
      : (op.tool === 'arrow' || op.tool === 'rect') && Math.hypot(op.to.x - op.from.x, op.to.y - op.from.y) < 2
    if (keep && !empty) onAdd(op)
    onPending(false)
    painter.current()
    return true
  }

  // The colour and size chosen last are the ones kept.
  const commitText = () => {
    if (!text || !box.current) return
    const value = box.current.value.replace(/\s+$/, '')
    // Taken once, also if asked again before the box is gone.
    box.current.value = ''
    setText(null)
    setTyped('')
    if (value) onAdd({ tool: 'text', at: text, text: value, color, size: textSizes[level] })
    onPending(false)
  }

  useImperativeHandle(ref, () => ({
    finish: () => { endDrag(true); commitText() },
    cancel: () => endDrag(false)
  }))

  const down = (event: React.PointerEvent) => {
    if (event.button !== 0 || !tool || drag.current || event.target === box.current) return
    event.preventDefault()
    if (text) { commitText(); return }
    const at = pointAt(event.clientX, event.clientY)
    if (tool === 'text') {
      setText({ x: Math.round(at.x), y: Math.round(at.y - lineHeight(textSizes[level]) / 2) })
      return
    }
    const op: Op = tool === 'crop' ? { tool, box: boxBetween(at, at) }
      : tool === 'hide' ? { tool, color, box: boxBetween(at, at) }
      : tool === 'pen' ? { tool, color, width: widths[level], points: [at] }
      : tool === 'highlight' ? { tool, color, width: highlightWidths[level], points: [at] }
      : { tool, color, width: widths[level], from: at, to: at }
    event.currentTarget.setPointerCapture(event.pointerId)
    drag.current = { start: at, op, pointer: event.pointerId, x: event.clientX, y: event.clientY }
    onPending(true)
    painter.current()
  }
  const move = (event: React.PointerEvent) => {
    if (drag.current?.pointer !== event.pointerId) return
    drag.current.x = event.clientX
    drag.current.y = event.clientY
    stretch()
  }
  const up = (event: React.PointerEvent) => {
    if (drag.current?.pointer !== event.pointerId) return
    move(event)
    endDrag(true)
  }

  const size = textSizes[level]
  const lines = typed.split('\n')
  // Wide enough that the box never wraps a line.
  const measureText = () => {
    const context = canvas.current?.getContext('2d')
    if (!context) return 0
    context.save()
    context.font = font(size)
    const width = Math.max(0, ...lines.map((line) => context.measureText(line).width))
    context.restore()
    return width
  }

  return <div className="edit-frame" ref={frame} onScroll={() => { stretch(); painter.current() }}>
    <div className={`edit-sheet ${tool === 'text' ? 'typing' : tool ? 'drawing' : ''}`} ref={sheet}
      style={{ width: crop.width * scale, height: crop.height * scale }}
      onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={() => endDrag(false)}>
      <canvas ref={canvas} role="img" aria-label="Picture being edited"/>
      {text && <textarea ref={box} autoFocus wrap="off" spellCheck={false} aria-label="Text to add to the picture" value={typed}
        onChange={(event) => { setTyped(event.target.value); onPending(!!event.target.value.trim()) }}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing || event.keyCode === 229) return
          if (event.key === 'Escape' || (event.key === 'Enter' && event.ctrlKey)) {
            event.preventDefault()
            event.stopPropagation()
            if (!event.repeat) commitText()
          }
        }}
        style={{
          left: (text.x - crop.x) * scale, top: (text.y - crop.y) * scale, color,
          font: font(size * scale), lineHeight: `${lineHeight(size) * scale}px`,
          width: (measureText() + size) * scale, height: lineHeight(size) * lines.length * scale
        }}/>}
    </div>
  </div>
}

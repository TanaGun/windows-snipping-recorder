import { useEffect, useImperativeHandle, useLayoutEffect, useRef, useState, type Ref } from 'react'
import {
  boxBetween, cropOf, font, highlightWidths, paint, textLine, textSizes, widths,
  type Op, type Point, type Shape, type Tool
} from './paint'
import { bounds, gripCursors, handleAt, handles, inReach, move, nextZoom, resize, topmost } from './geometry'

export type ZoomTo = 'in' | 'out' | 'fit' | 'full'
export type SheetHandle = {
  /** Ends the text, stroke or move in progress and keeps it. */
  finish: () => void
  /** Drops a stroke or move in progress. False if there was none. */
  cancel: () => boolean
  /** Around `at`, in the window; without it around the middle of what is shown. */
  zoom: (to: ZoomTo, at?: { x: number; y: number }) => void
  /** Moves the selected shape. `repeat`: the key is held, so it stays one step. */
  nudge: (dx: number, dy: number, repeat: boolean) => void
  /** Opens the selected text for typing. */
  retype: () => void
}

type Props = {
  ref: Ref<SheetHandle>
  picture: ImageBitmap
  ops: Op[]
  tool: Tool | null
  color: string
  level: number
  family: string
  selected: Shape | undefined
  onAdd: (op: Op) => void
  /** `merge`: part of the step before. */
  onReplace: (shape: Shape, merge?: boolean) => void
  onRemove: (id: number) => void
  onSelect: (id: number | null) => void
  /** Whether there is something that `finish` would keep. */
  onPending: (pending: boolean) => void
  /** Screen pixels for one pixel of the picture, and whether that is fitted to the width. */
  onZoom: (ratio: number, fit: boolean) => void
}

type Drag = { pointer: number; start: Point; x: number; y: number } & (
  | { kind: 'draw'; op: Op }
  /** `handle` is -1 while the whole shape is moved. */
  | { kind: 'edit'; op: Shape; original: Shape; handle: number; moved: boolean; from: { x: number; y: number } }
)

/** Sizes on the screen, in CSS pixels. */
const reach = 5
const grip = 9

/** A colour of styles/theme.css, for what is painted on the screen only. */
const theme = (name: string) => getComputedStyle(document.documentElement).getPropertyValue(name).trim()

let ids = 0
export const newId = () => ++ids

/** The picture as it will be saved, and the mouse on it. Only what is visible is drawn. */
export function EditorSheet({ ref, picture, ops, tool, color, level, family, selected, onAdd, onReplace, onRemove, onSelect, onPending, onZoom }: Props) {
  const frame = useRef<HTMLDivElement>(null)
  const sheet = useRef<HTMLDivElement>(null)
  const canvas = useRef<HTMLCanvasElement>(null)
  const box = useRef<HTMLTextAreaElement>(null)
  // 'fit' is to the width, with one screen pixel for a picture pixel at most.
  const zoom = useRef<number | 'fit'>('fit')
  // CSS pixels for one pixel of the picture.
  const [scale, setScale] = useState(1)
  const [fitted, setFitted] = useState(true)
  // What stays under the pointer while the zoom changes.
  const anchor = useRef<{ point: Point; x: number; y: number } | null>(null)
  // `id` is null for a new text.
  const [text, setText] = useState<{ id: number | null; at: Point } | null>(null)
  const [typed, setTyped] = useState('')
  const drag = useRef<Drag | null>(null)
  const nudged = useRef<Shape | null>(null)
  const crop = cropOf(ops, picture.width, picture.height)
  const retyped = text && text.id !== null ? ops.find((op): op is Extract<Shape, { tool: 'text' }> => op.id === text.id && op.tool === 'text') : undefined

  const context = () => canvas.current!.getContext('2d')!

  /** The edits as shown, with what is in progress. */
  const shown = () => {
    const active = drag.current
    if (active?.kind === 'draw') return active.op.tool !== 'crop' ? [...ops, active.op] : ops
    if (active?.kind === 'edit') return ops.map((op) => op.id === active.op.id ? active.op : op)
    // The text box stands for the text being typed.
    return retyped ? ops.filter((op) => op !== retyped) : ops
  }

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
    const ratio = scale * dpr
    context.setTransform(1, 0, 0, 1, 0, 0)
    context.clearRect(0, 0, target.width, target.height)
    context.setTransform(ratio, 0, 0, ratio, -left - crop.x * ratio, -top - crop.y * ratio)
    // Enlarged, the pixels of the picture are shown as they are.
    context.imageSmoothingEnabled = ratio < 1.001
    context.imageSmoothingQuality = 'high'
    const x = Math.max(0, Math.floor(crop.x + left / ratio))
    const y = Math.max(0, Math.floor(crop.y + top / ratio))
    const area = {
      x, y,
      width: Math.min(crop.x + crop.width, Math.ceil(crop.x + right / ratio)) - x,
      height: Math.min(crop.y + crop.height, Math.ceil(crop.y + bottom / ratio)) - y
    }
    if (area.width <= 0 || area.height <= 0) return
    const active = drag.current
    paint(context, picture, area, shown())
    if (active?.kind === 'draw' && active.op.tool === 'crop') {
      const { box: keep } = active.op
      context.fillStyle = theme('--cut')
      context.beginPath()
      context.rect(crop.x, crop.y, crop.width, crop.height)
      context.rect(keep.x, keep.y, keep.width, keep.height)
      context.fill('evenodd')
      // Dark and light, so that the edge shows on any picture.
      for (const [width, colour] of [[4, theme('--mark-dark')], [2, theme('--white')]] as const) {
        context.strokeStyle = colour
        context.lineWidth = width / scale
        context.strokeRect(keep.x, keep.y, keep.width, keep.height)
      }
    }
    // Marks of the selection, on the screen only.
    const marked = active?.kind === 'edit' ? active.op : !text ? selected : undefined
    if (marked) {
      const around = bounds(context, marked)
      const unit = 1 / scale
      context.lineWidth = unit * 2
      // Light and dark dashes, so that they show on any picture.
      const strokes: [number[], string][] = [[[], theme('--white')], [[5 * unit, 4 * unit], theme('--mark-dark')]]
      for (const [dash, stroke] of strokes) {
        context.setLineDash(dash)
        context.strokeStyle = stroke
        context.strokeRect(around.x - 2 * unit, around.y - 2 * unit, around.width + 4 * unit, around.height + 4 * unit)
      }
      context.setLineDash([])
      context.fillStyle = theme('--white')
      context.strokeStyle = theme('--mark-dark')
      for (const handle of handles(marked)) {
        context.fillRect(handle.x - grip * unit / 2, handle.y - grip * unit / 2, grip * unit, grip * unit)
        context.strokeRect(handle.x - grip * unit / 2, handle.y - grip * unit / 2, grip * unit, grip * unit)
      }
    }
  }
  const painter = useRef(repaint)
  painter.current = repaint

  const scaleFor = (to: number | 'fit') => {
    const width = frame.current?.clientWidth
    const dpr = window.devicePixelRatio
    if (to !== 'fit') return to / dpr
    return width ? Math.min(1 / dpr, width / crop.width) : null
  }

  const measure = () => {
    const next = scaleFor(zoom.current)
    if (next) setScale(next)
    const point = anchor.current, inner = sheet.current
    if (point && inner && frame.current) {
      anchor.current = null
      const whole = inner.getBoundingClientRect()
      frame.current.scrollLeft += whole.left + (point.point.x - crop.x) * scale - point.x
      frame.current.scrollTop += whole.top + (point.point.y - crop.y) * scale - point.y
      stretch()
    }
    painter.current()
    onZoom(scale * window.devicePixelRatio, fitted)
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

  const unclamped = (clientX: number, clientY: number): Point => {
    const whole = sheet.current!.getBoundingClientRect()
    return { x: crop.x + (clientX - whole.left) / scale, y: crop.y + (clientY - whole.top) / scale }
  }
  const pointAt = (clientX: number, clientY: number): Point => {
    const { x, y } = unclamped(clientX, clientY)
    const within = (value: number, from: number, length: number) => Math.min(Math.max(value, from), from + length)
    return { x: within(x, crop.x, crop.width), y: within(y, crop.y, crop.height) }
  }

  const zoomTo = (to: ZoomTo, at?: { x: number; y: number }) => {
    const ratio = scale * window.devicePixelRatio
    const next = to === 'fit' ? 'fit' : to === 'full' ? 1 : nextZoom(ratio, to)
    const after = scaleFor(next)
    if (!after || !frame.current) return
    zoom.current = next
    setFitted(next === 'fit')
    if (Math.abs(after - scale) < 1e-9) return
    const view = frame.current.getBoundingClientRect()
    const x = at?.x ?? view.left + frame.current.clientWidth / 2
    const y = at?.y ?? view.top + frame.current.clientHeight / 2
    anchor.current = { point: unclamped(x, y), x, y }
    setScale(after)
  }

  // Ctrl and the wheel. Listened to here, because React's listener cannot stop the scrolling.
  const wheel = useRef((_: WheelEvent) => {})
  const turned = useRef(0)
  wheel.current = (event) => {
    if (!event.ctrlKey) return
    event.preventDefault()
    // A touchpad sends many small turns.
    turned.current += event.deltaY
    if (Math.abs(turned.current) < 40) return
    zoomTo(turned.current < 0 ? 'in' : 'out', { x: event.clientX, y: event.clientY })
    turned.current = 0
  }
  useEffect(() => {
    const listener = (event: WheelEvent) => wheel.current(event)
    const target = frame.current!
    target.addEventListener('wheel', listener, { passive: false })
    return () => target.removeEventListener('wheel', listener)
  }, [])

  const stretch = () => {
    const active = drag.current
    if (!active) return
    const point = pointAt(active.x, active.y)
    if (active.kind === 'edit') {
      // A click that shakes a little moves nothing.
      if (!active.moved && Math.hypot(active.x - active.from.x, active.y - active.from.y) < 3) return
      active.moved = true
      onPending(true)
      const dx = point.x - active.start.x, dy = point.y - active.start.y
      if (active.handle >= 0) {
        const held = handles(active.original)[active.handle]
        active.op = resize(active.original, active.handle, { x: held.x + dx, y: held.y + dy })
      } else {
        active.op = move(active.original, ...inReach(context(), active.original, Math.round(dx), Math.round(dy), crop))
      }
    } else {
      const op = active.op
      if (op.tool === 'pen' || op.tool === 'highlight') {
        const last = op.points[op.points.length - 1]
        if (last.x !== point.x || last.y !== point.y) op.points.push(point)
      } else if (op.tool === 'arrow' || op.tool === 'rect') op.to = point
      else if (op.tool === 'crop' || op.tool === 'hide') op.box = boxBetween(active.start, point)
    }
    painter.current()
  }

  const endDrag = (keep: boolean) => {
    const active = drag.current
    if (!active) return false
    drag.current = null
    if (active.kind === 'edit') {
      const { op } = active
      const changed = JSON.stringify(op) !== JSON.stringify(active.original)
      // Resized to nothing, it stays as it was.
      const gone = (op.tool === 'arrow' || op.tool === 'rect') && Math.hypot(op.to.x - op.from.x, op.to.y - op.from.y) < 2
      if (keep && changed && !gone) onReplace(op)
      onPending(false)
      painter.current()
      // A press that moved nothing is not something to cancel.
      return active.moved
    }
    const op = active.op
    const empty = op.tool === 'crop' ? op.box.width < 4 || op.box.height < 4
      : op.tool === 'hide' ? !op.box.width || !op.box.height
      : (op.tool === 'arrow' || op.tool === 'rect') && Math.hypot(op.to.x - op.from.x, op.to.y - op.from.y) < 2
    if (keep && !empty) onAdd(op)
    onPending(false)
    painter.current()
    return true
  }

  // For a new text, the colour, size and font chosen last are the ones kept.
  const commitText = () => {
    if (!text || !box.current) return
    const value = box.current.value.replace(/\s+$/, '')
    // Taken once, also if asked again before the box is gone.
    const taken = box.current.dataset.taken
    box.current.dataset.taken = 'yes'
    setText(null)
    setTyped('')
    if (taken) return
    if (text.id === null) {
      if (value) onAdd({ id: newId(), tool: 'text', at: text.at, text: value, color, size: textSizes[level], family })
    } else if (retyped) {
      if (!value) { onRemove(retyped.id); onSelect(null) }
      else if (value !== retyped.text) onReplace({ ...retyped, text: value })
    }
    onPending(false)
  }

  const openText = (shape: Shape | undefined) => {
    if (shape?.tool !== 'text' || text) return
    onSelect(shape.id)
    setTyped(shape.text)
    setText({ id: shape.id, at: shape.at })
  }

  useImperativeHandle(ref, () => ({
    finish: () => { endDrag(true); commitText() },
    cancel: () => endDrag(false),
    zoom: zoomTo,
    nudge: (dx, dy, repeat) => {
      // While the mouse holds it, the mouse moves it.
      if (drag.current || !selected) return
      const [x, y] = inReach(context(), selected, dx, dy, crop)
      if (!x && !y) return
      const next = move(selected, x, y)
      const merge = repeat && nudged.current === selected
      nudged.current = next
      onReplace(next, merge)
    },
    retype: () => openText(selected)
  }))

  /** What a press at `point` would take hold of. */
  const under = (point: Point) => {
    if (selected) {
      const handle = handleAt(selected, point, grip / scale)
      if (handle >= 0) return { shape: selected, handle }
    }
    const shape = topmost(context(), ops, point, reach / scale)
    return shape && { shape, handle: -1 }
  }

  const down = (event: React.PointerEvent) => {
    if (event.button !== 0 || !tool || drag.current || event.target === box.current) return
    event.preventDefault()
    // So that Enter and the arrow keys are for the picture, not for a button used before.
    if (document.activeElement instanceof HTMLElement && document.activeElement !== box.current) document.activeElement.blur()
    if (text) { commitText(); return }
    const at = pointAt(event.clientX, event.clientY)
    const held = { pointer: event.pointerId, start: at, x: event.clientX, y: event.clientY }
    if (tool === 'select') {
      const found = under(at)
      onSelect(found?.shape.id ?? null)
      if (!found) return
      event.currentTarget.setPointerCapture(event.pointerId)
      drag.current = { ...held, kind: 'edit', op: found.shape, original: found.shape, handle: found.handle, moved: false, from: { x: event.clientX, y: event.clientY } }
      return
    }
    if (tool === 'text') {
      const { height } = textLine(context(), textSizes[level], family)
      setText({ id: null, at: { x: Math.round(at.x), y: Math.round(at.y - height / 2) } })
      return
    }
    const id = newId()
    const op: Op = tool === 'crop' ? { id, tool, box: boxBetween(at, at) }
      : tool === 'hide' ? { id, tool, color, box: boxBetween(at, at) }
      : tool === 'pen' ? { id, tool, color, width: widths[level], points: [at] }
      : tool === 'highlight' ? { id, tool, color, width: highlightWidths[level], points: [at] }
      : { id, tool, color, width: widths[level], from: at, to: at }
    event.currentTarget.setPointerCapture(event.pointerId)
    drag.current = { ...held, kind: 'draw', op }
    onPending(true)
    painter.current()
  }
  const moved = (event: React.PointerEvent) => {
    if (!drag.current) {
      const found = tool === 'select' && !text ? under(pointAt(event.clientX, event.clientY)) : undefined
      sheet.current!.style.cursor = !found ? '' : found.handle < 0 ? 'move' : found.shape.tool === 'arrow' ? 'crosshair' : gripCursors[found.handle]
      return
    }
    if (drag.current.pointer !== event.pointerId) return
    drag.current.x = event.clientX
    drag.current.y = event.clientY
    stretch()
  }
  const up = (event: React.PointerEvent) => {
    if (drag.current?.pointer !== event.pointerId) return
    moved(event)
    endDrag(true)
  }
  const twice = (event: React.MouseEvent) => {
    if (tool !== 'select' || event.target === box.current) return
    openText(topmost(context(), ops, pointAt(event.clientX, event.clientY), reach / scale))
  }

  const style = retyped ?? { color, size: textSizes[level], family }
  const lines = typed.split('\n')
  // Wide enough that the box never wraps a line.
  const measureText = () => {
    const context = canvas.current?.getContext('2d')
    if (!context) return 0
    context.save()
    context.font = font(style.size, style.family)
    const width = Math.max(0, ...lines.map((line) => context.measureText(line).width))
    context.restore()
    return width
  }
  const textBox = () => {
    if (!text || !canvas.current) return null
    const { height } = textLine(context(), style.size, style.family)
    // Room around the lines, so that tall letters and Thai marks are not cut off.
    const room = Math.ceil(style.size / 2) * scale
    return <textarea ref={box} autoFocus wrap="off" spellCheck={false} aria-label="Text to add to the picture" value={typed}
      onFocus={(event) => { const end = event.target.value.length; if (text.id !== null) event.target.setSelectionRange(end, end) }}
      onChange={(event) => { setTyped(event.target.value); onPending(retyped ? event.target.value !== retyped.text : !!event.target.value.trim()) }}
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing || event.keyCode === 229) return
        if (event.key === 'Escape' || (event.key === 'Enter' && event.ctrlKey)) {
          event.preventDefault()
          event.stopPropagation()
          if (!event.repeat) commitText()
        }
      }}
      style={{
        left: (text.at.x - crop.x) * scale - room, top: (text.at.y - crop.y) * scale - room, color: style.color,
        font: font(style.size * scale, style.family), lineHeight: `${height * scale}px`, padding: room,
        width: (measureText() + style.size) * scale + 2 * room, height: height * lines.length * scale + 2 * room
      }}/>
  }

  return <div className={`edit-frame ${fitted ? '' : 'zoomed'}`} ref={frame} onScroll={() => { stretch(); painter.current() }}>
    <div className={`edit-sheet ${tool === 'text' ? 'typing' : tool && tool !== 'select' ? 'drawing' : ''}`} ref={sheet}
      style={{ width: crop.width * scale, height: crop.height * scale }}
      onPointerDown={down} onPointerMove={moved} onPointerUp={up} onPointerCancel={() => endDrag(false)} onDoubleClick={twice}>
      <canvas ref={canvas} role="img" aria-label="Picture being edited"/>
      {textBox()}
    </div>
  </div>
}

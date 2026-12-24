import { useEffect, useState, type PointerEvent } from 'react'
import { convertFileSrc, invoke } from '@tauri-apps/api/core'

type FrameInfo = { path: string; width: number; height: number; scrolling: boolean }
type Point = { x: number; y: number }

const cancel = () => { invoke('cancel_region').catch(() => {}) }

const pointOf = (event: PointerEvent): Point => ({
  x: Math.min(Math.max(event.clientX, 0), window.innerWidth),
  y: Math.min(Math.max(event.clientY, 0), window.innerHeight),
})

const boxOf = (a: Point, b: Point) => ({
  x: Math.min(a.x, b.x), y: Math.min(a.y, b.y),
  width: Math.abs(b.x - a.x), height: Math.abs(b.y - a.y),
})

const DEFAULT_HINT = 'Drag to capture a region'
const SCROLL_HINT = 'Drag over what scrolls, leaving out the scrollbar. It scrolls down by itself; press Esc to stop.'

export function RegionOverlay() {
  const [frame, setFrame] = useState<FrameInfo | null>(null)
  const [drag, setDrag] = useState<{ start: Point; current: Point } | null>(null)
  // Empty until a selection is refused.
  const [problem, setProblem] = useState('')

  useEffect(() => {
    invoke<FrameInfo>('region_frame_info').then(setFrame).catch(cancel)
    const onKeyDown = (event: KeyboardEvent) => { if (event.key === 'Escape') cancel() }
    const onContextMenu = (event: MouseEvent) => { event.preventDefault(); cancel() }
    window.addEventListener('keydown', onKeyDown)
    window.addEventListener('contextmenu', onContextMenu)
    return () => {
      window.removeEventListener('keydown', onKeyDown)
      window.removeEventListener('contextmenu', onContextMenu)
    }
  }, [])

  if (!frame) return null

  const box = drag ? boxOf(drag.start, drag.current) : null
  // The same edge rounding as css_rect_to_pixels in region.rs.
  const pixels = (from: number, length: number, image: number, view: number) =>
    Math.round((from + length) * (image / view)) - Math.round(from * (image / view))

  return <div
    className={`region-overlay ${box ? 'dragging' : ''}`}
    onPointerDown={(event) => {
      if (event.button !== 0) return
      event.preventDefault()
      event.currentTarget.setPointerCapture(event.pointerId)
      const point = pointOf(event)
      setProblem('')
      setDrag({ start: point, current: point })
    }}
    onPointerMove={(event) => { if (drag) setDrag({ start: drag.start, current: pointOf(event) }) }}
    onPointerUp={(event) => {
      if (event.button !== 0 || !drag) return
      setDrag(null)
      invoke('complete_region', {
        rect: boxOf(drag.start, pointOf(event)),
        innerWidth: window.innerWidth,
        innerHeight: window.innerHeight,
      }).catch((error) => setProblem(String(error)))
    }}
    onPointerCancel={() => setDrag(null)}
  >
    <img src={convertFileSrc(frame.path)} alt="" draggable={false} onLoad={() => { invoke('region_overlay_ready').catch(() => {}) }}/>
    <div className="region-help">{problem || (frame.scrolling ? SCROLL_HINT : DEFAULT_HINT)} <kbd>Esc</kbd> or right click to cancel</div>
    {box && <div className="region-selection" style={{ left: box.x, top: box.y, width: box.width, height: box.height }}>
      <span className={box.y < 28 ? 'inside' : ''}>{pixels(box.x, box.width, frame.width, window.innerWidth)} × {pixels(box.y, box.height, frame.height, window.innerHeight)}</span>
    </div>}
  </div>
}

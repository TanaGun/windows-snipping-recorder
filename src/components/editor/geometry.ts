// Where the edits are: what a click selects, its handles, moving and resizing, and the
// zoom steps. All in the pixels of the picture.

import { arrowHead, font, textLine, type Box, type Context, type Op, type Point, type Shape } from './paint.ts'

/** The box that holds all of it. */
export function bounds(context: Context, shape: Shape): Box {
  if (shape.tool === 'hide') return shape.box
  if (shape.tool === 'text') {
    const { height, baseline } = textLine(context, shape.size, shape.family)
    context.save()
    context.font = font(shape.size, shape.family)
    context.textBaseline = 'alphabetic'
    const lines = shape.text.split('\n').map((line) => context.measureText(line))
    context.restore()
    // Thai marks and tall fonts can reach outside the lines.
    const top = Math.min(0, ...lines.map((line, i) => i * height + baseline - line.actualBoundingBoxAscent))
    const bottom = Math.max(lines.length * height, ...lines.map((line, i) => i * height + baseline + line.actualBoundingBoxDescent))
    const width = Math.max(1, ...lines.map((line) => line.width))
    return { x: shape.at.x, y: shape.at.y + top, width, height: bottom - top }
  }
  const points = 'points' in shape ? shape.points
    : shape.tool === 'arrow' ? [shape.from, shape.to, ...arrowHead(shape.from, shape.to, shape.width).corners]
    : [shape.from, shape.to]
  const xs = points.map((p) => p.x), ys = points.map((p) => p.y)
  const half = shape.width / 2
  // Not spread into Math.min, as a long stroke has more points than a call takes.
  const least = (values: number[]) => values.reduce((a, b) => Math.min(a, b))
  const most = (values: number[]) => values.reduce((a, b) => Math.max(a, b))
  const x = least(xs) - half, y = least(ys) - half
  return { x, y, width: most(xs) + half - x, height: most(ys) + half - y }
}

function toSegment(p: Point, a: Point, b: Point) {
  const dx = b.x - a.x, dy = b.y - a.y
  const along = dx || dy ? Math.min(1, Math.max(0, ((p.x - a.x) * dx + (p.y - a.y) * dy) / (dx * dx + dy * dy))) : 0
  return Math.hypot(p.x - a.x - along * dx, p.y - a.y - along * dy)
}

function inTriangle(p: Point, a: Point, b: Point, c: Point) {
  const side = (u: Point, v: Point) => Math.sign((v.x - u.x) * (p.y - u.y) - (v.y - u.y) * (p.x - u.x))
  const sides = [side(a, b), side(b, c), side(c, a)]
  return !(sides.includes(1) && sides.includes(-1))
}

const inBox = (p: Point, box: Box, around: number) =>
  p.x >= box.x - around && p.x <= box.x + box.width + around && p.y >= box.y - around && p.y <= box.y + box.height + around

/** Whether `p` is on the shape, or within `tolerance` of it. A rectangle is its frame only. */
export function hit(context: Context, shape: Shape, p: Point, tolerance: number): boolean {
  if (shape.tool === 'hide' || shape.tool === 'text') return inBox(p, bounds(context, shape), tolerance)
  const near = shape.width / 2 + tolerance
  if ('points' in shape) {
    const { points } = shape
    return points.some((point, i) => toSegment(p, points[Math.max(0, i - 1)], point) <= near)
  }
  const { from, to } = shape
  if (shape.tool === 'rect') {
    const corners = [from, { x: to.x, y: from.y }, to, { x: from.x, y: to.y }]
    return corners.some((corner, i) => toSegment(p, corner, corners[(i + 1) % 4]) <= near)
  }
  const [left, right] = arrowHead(from, to, shape.width).corners
  return toSegment(p, from, to) <= near || inTriangle(p, to, left, right)
    || [toSegment(p, to, left), toSegment(p, to, right), toSegment(p, left, right)].some((far) => far <= tolerance)
}

/** The one drawn last under `p`, among those that are in the part kept. */
export function topmost(context: Context, ops: Op[], p: Point, tolerance: number): Shape | undefined {
  for (let i = ops.length - 1; i >= 0; i--) {
    const op = ops[i]
    if (op.tool !== 'crop' && hit(context, op, p, tolerance)) return op
  }
}

/** Corners and sides of a box, as parts of its width and height. */
const grips = [[0, 0], [0.5, 0], [1, 0], [1, 0.5], [1, 1], [0.5, 1], [0, 1], [0, 0.5]]
export const gripCursors = ['nwse-resize', 'ns-resize', 'nesw-resize', 'ew-resize', 'nwse-resize', 'ns-resize', 'nesw-resize', 'ew-resize']

/** The rectangle that is resized: of a cover, or between the corners of a rectangle. */
function frameOf(shape: Shape): Box | null {
  if (shape.tool === 'hide') return shape.box
  if (shape.tool !== 'rect') return null
  const { from, to } = shape
  return { x: Math.min(from.x, to.x), y: Math.min(from.y, to.y), width: Math.abs(to.x - from.x), height: Math.abs(to.y - from.y) }
}

/** The two ends of an arrow, eight places around a rectangle or cover, none for others. */
export function handles(shape: Shape): Point[] {
  if (shape.tool === 'arrow') return [shape.from, shape.to]
  const box = frameOf(shape)
  return box ? grips.map(([x, y]) => ({ x: box.x + x * box.width, y: box.y + y * box.height })) : []
}

/** The handle within `radius` of `p`, or -1. A small shape keeps room in it to move it by. */
export function handleAt(shape: Shape, p: Point, radius: number) {
  const box = frameOf(shape)
  if (box) radius = Math.min(radius, Math.max(radius / 2, Math.min(box.width, box.height) / 3))
  let found = -1, best = radius
  handles(shape).forEach((handle, i) => {
    const far = Math.hypot(p.x - handle.x, p.y - handle.y)
    if (far <= best) { found = i; best = far }
  })
  return found
}

export function move(shape: Shape, dx: number, dy: number): Shape {
  const by = (p: Point) => ({ x: p.x + dx, y: p.y + dy })
  if (shape.tool === 'hide') return { ...shape, box: { ...shape.box, ...by(shape.box) } }
  if (shape.tool === 'text') return { ...shape, at: by(shape.at) }
  if ('points' in shape) return { ...shape, points: shape.points.map(by) }
  return { ...shape, from: by(shape.from), to: by(shape.to) }
}

/** `dx` and `dy` cut so that some of it stays in the part kept, where it can be selected. */
export function inReach(context: Context, shape: Shape, dx: number, dy: number, crop: Box): [number, number] {
  const box = bounds(context, shape)
  const limit = (by: number, at: number, length: number, from: number, size: number) => {
    const least = Math.min(8, length, size)
    // Never forced to move: what is already further out only may not go further.
    return Math.min(Math.max(by, Math.min(0, Math.ceil(from + least - at - length))), Math.max(0, Math.floor(from + size - least - at)))
  }
  return [limit(dx, box.x, box.width, crop.x, crop.width), limit(dy, box.y, box.height, crop.y, crop.height)]
}

/** The shape with handle `handle` at `p`, on whole pixels. */
export function resize(shape: Shape, handle: number, p: Point): Shape {
  const to = { x: Math.round(p.x), y: Math.round(p.y) }
  if (shape.tool === 'arrow') return handle ? { ...shape, to } : { ...shape, from: to }
  const box = frameOf(shape)
  if (!box) return shape
  const [gx, gy] = grips[handle]
  const x0 = gx === 0 ? to.x : box.x, x1 = gx === 1 ? to.x : box.x + box.width
  const y0 = gy === 0 ? to.y : box.y, y1 = gy === 1 ? to.y : box.y + box.height
  const x = Math.min(x0, x1), y = Math.min(y0, y1)
  if (shape.tool === 'hide') return { ...shape, box: { x, y, width: Math.max(1, Math.abs(x1 - x0)), height: Math.max(1, Math.abs(y1 - y0)) } }
  return shape.tool === 'rect' ? { ...shape, from: { x, y }, to: { x: Math.max(x0, x1), y: Math.max(y0, y1) } } : shape
}

/** Screen pixels for one pixel of the picture, above fitting it to the width. */
export const zoomSteps = [1, 1.5, 2, 3, 4]

/** The zoom after `ratio`, the one shown now. */
export function nextZoom(ratio: number, direction: 'in' | 'out'): number | 'fit' {
  if (direction === 'in') return zoomSteps.find((step) => step > ratio + 0.001) ?? zoomSteps[zoomSteps.length - 1]
  return [...zoomSteps].reverse().find((step) => step < ratio - 0.001) ?? 'fit'
}

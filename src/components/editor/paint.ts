// What the edits are and how they are drawn. The screen and the saved file use the same
// drawing, in the pixels of the picture.

export type Tool = 'crop' | 'pen' | 'highlight' | 'arrow' | 'rect' | 'text' | 'hide'
export type Point = { x: number; y: number }
export type Box = { x: number; y: number; width: number; height: number }
export type Op =
  | { tool: 'crop'; box: Box }
  | { tool: 'hide'; box: Box; color: string }
  | { tool: 'pen' | 'highlight'; points: Point[]; color: string; width: number }
  | { tool: 'arrow' | 'rect'; from: Point; to: Point; color: string; width: number }
  | { tool: 'text'; at: Point; text: string; color: string; size: number }
  /** Discards everything before it, and can itself be undone. */
  | { tool: 'clear' }

export const colors = [
  ['Red', '#e5262b'], ['Yellow', '#ffd400'], ['Green', '#1fa445'],
  ['Blue', '#1668e3'], ['Black', '#000000'], ['White', '#ffffff']
] as const

/** Thin, medium and thick, in picture pixels. */
export const widths = [3, 6, 12]
export const highlightWidths = [14, 24, 40]
export const textSizes = [18, 30, 48]

export const lineHeight = (size: number) => Math.round(size * 1.4)
export const fontFamily = '"Segoe UI", "Leelawadee UI", sans-serif'
export const font = (size: number) => `600 ${size}px ${fontFamily}`

/** The edits that count. */
export const current = (done: Op[]) => done.slice(done.map((op) => op.tool).lastIndexOf('clear') + 1)

/** The part of the picture that is kept. */
export function cropOf(ops: Op[], width: number, height: number): Box {
  for (let i = ops.length - 1; i >= 0; i--) {
    const op = ops[i]
    if (op.tool === 'crop') return op.box
  }
  return { x: 0, y: 0, width, height }
}

/** The whole pixels that the rectangle between two points touches. */
export function boxBetween(a: Point, b: Point): Box {
  const x = Math.floor(Math.min(a.x, b.x))
  const y = Math.floor(Math.min(a.y, b.y))
  return { x, y, width: Math.ceil(Math.max(a.x, b.x)) - x, height: Math.ceil(Math.max(a.y, b.y)) - y }
}

function path(context: Context, points: Point[]) {
  context.beginPath()
  context.moveTo(points[0].x, points[0].y)
  // A single point is a dot.
  for (const point of points.length > 1 ? points.slice(1) : points) context.lineTo(point.x, point.y)
  context.stroke()
}

type Context = CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D

function draw(context: Context, op: Op) {
  if (op.tool === 'crop' || op.tool === 'clear') return
  context.save()
  if (op.tool === 'hide') {
    // Solid, on whole pixels: nothing of what is under it is left.
    context.fillStyle = op.color
    context.fillRect(op.box.x, op.box.y, op.box.width, op.box.height)
  } else if (op.tool === 'text') {
    context.fillStyle = op.color
    context.font = font(op.size)
    context.textBaseline = 'alphabetic'
    // Where a line of text of this height has its baseline in the text box.
    const metrics = context.measureText('Mg')
    const above = metrics.fontBoundingBoxAscent
    const baseline = (lineHeight(op.size) - above - metrics.fontBoundingBoxDescent) / 2 + above
    op.text.split('\n').forEach((line, index) => context.fillText(line, op.at.x, op.at.y + index * lineHeight(op.size) + baseline))
  } else {
    context.strokeStyle = context.fillStyle = op.color
    context.lineWidth = op.width
    context.lineCap = context.lineJoin = 'round'
    if ('points' in op) {
      if (op.tool === 'highlight') context.globalAlpha = 0.4
      path(context, op.points)
    } else if (op.tool === 'rect') {
      context.lineJoin = 'miter'
      context.strokeRect(Math.min(op.from.x, op.to.x), Math.min(op.from.y, op.to.y), Math.abs(op.to.x - op.from.x), Math.abs(op.to.y - op.from.y))
    } else {
      const angle = Math.atan2(op.to.y - op.from.y, op.to.x - op.from.x)
      const length = Math.hypot(op.to.x - op.from.x, op.to.y - op.from.y)
      const head = Math.min(length, Math.max(14, op.width * 4))
      const corner = (side: number) => [op.to.x - head * Math.cos(angle + side), op.to.y - head * Math.sin(angle + side)] as const
      // The line ends inside the head, so that the tip stays sharp.
      path(context, [op.from, { x: op.to.x - head * 0.7 * Math.cos(angle), y: op.to.y - head * 0.7 * Math.sin(angle) }])
      context.beginPath()
      context.moveTo(op.to.x, op.to.y)
      context.lineTo(...corner(0.45))
      context.lineTo(...corner(-0.45))
      context.closePath()
      context.fill()
    }
  }
  context.restore()
}

/** Draws the part `area` of the picture with its edits. The caller sets the transform. */
export function paint(context: Context, picture: ImageBitmap, area: Box, ops: Op[]) {
  context.drawImage(picture, area.x, area.y, area.width, area.height, area.x, area.y, area.width, area.height)
  for (const op of ops) draw(context, op)
}

/** The edited picture at its own resolution, as PNG data. */
export async function renderPng(picture: ImageBitmap, ops: Op[]) {
  const crop = cropOf(ops, picture.width, picture.height)
  const canvas = new OffscreenCanvas(crop.width, crop.height)
  // Drawn without the graphics card, so that untouched pixels stay exactly as they are.
  const context = canvas.getContext('2d', { willReadFrequently: true })
  if (!context) throw new Error('there is not enough memory to draw the picture')
  context.translate(-crop.x, -crop.y)
  paint(context, picture, crop, ops)
  const png = new Uint8Array(await (await canvas.convertToBlob({ type: 'image/png' })).arrayBuffer())
  canvas.width = canvas.height = 0
  return { png, width: crop.width, height: crop.height }
}

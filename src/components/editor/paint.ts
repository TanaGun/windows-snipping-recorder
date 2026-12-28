// What the edits are and how they are drawn. The screen and the saved file use the same
// drawing, in the pixels of the picture.

export type Tool = 'select' | 'crop' | 'pen' | 'highlight' | 'arrow' | 'rect' | 'text' | 'hide'
export type Point = { x: number; y: number }
export type Box = { x: number; y: number; width: number; height: number }
/** Something drawn, which can be selected. */
export type Shape = { id: number } & (
  | { tool: 'hide'; box: Box; color: string }
  | { tool: 'pen' | 'highlight'; points: Point[]; color: string; width: number }
  | { tool: 'arrow' | 'rect'; from: Point; to: Point; color: string; width: number }
  /** `family` is a font of this PC, or empty for the default. */
  | { tool: 'text'; at: Point; text: string; color: string; size: number; family: string }
)
export type Op = Shape | { id: number; tool: 'crop'; box: Box }

export const colors = [
  ['Red', '#e5262b'], ['Yellow', '#ffd400'], ['Green', '#1fa445'],
  ['Blue', '#1668e3'], ['Black', '#000000'], ['White', '#ffffff']
] as const

/** Thin, medium and thick, in picture pixels. */
export const widths = [3, 6, 12]
export const highlightWidths = [14, 24, 40]
export const textSizes = [18, 30, 48]

// Where a font has no Thai, or another letter, these give it, on the screen and in the file.
const fallbacks = '"Segoe UI", "Leelawadee UI", sans-serif'
/** The default is semibold. Other fonts are regular, so that no weight is made up. */
export const font = (size: number, family: string) =>
  family ? `400 ${size}px ${JSON.stringify(family)}, ${fallbacks}` : `600 ${size}px ${fallbacks}`

export type Context = CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D

/** The height of a line and where its baseline is in it, as in a text box of that line height. */
export function textLine(context: Context, size: number, family: string) {
  context.save()
  context.font = font(size, family)
  context.textBaseline = 'alphabetic'
  const { fontBoundingBoxAscent: above, fontBoundingBoxDescent: below } = context.measureText('Mg')
  context.restore()
  // More for a font that is taller than usual, so that its lines do not run into each other.
  const height = Math.max(Math.round(size * 1.4), Math.ceil(above + below))
  // A text box puts half of the room that is left above the letters, on whole pixels.
  return { height, baseline: Math.floor((height - above - below) / 2) + above }
}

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

/** The length and the corners of the head of an arrow. */
export function arrowHead(from: Point, to: Point, width: number) {
  const angle = Math.atan2(to.y - from.y, to.x - from.x)
  const length = Math.hypot(to.x - from.x, to.y - from.y)
  const head = Math.min(length, Math.max(14, width * 4))
  const corner = (side: number) => ({ x: to.x - head * Math.cos(angle + side), y: to.y - head * Math.sin(angle + side) })
  return { angle, head, corners: [corner(0.45), corner(-0.45)] }
}

function path(context: Context, points: Point[]) {
  context.beginPath()
  context.moveTo(points[0].x, points[0].y)
  // A single point is a dot.
  for (const point of points.length > 1 ? points.slice(1) : points) context.lineTo(point.x, point.y)
  context.stroke()
}

function draw(context: Context, op: Op) {
  if (op.tool === 'crop') return
  context.save()
  if (op.tool === 'hide') {
    // Solid, on whole pixels: nothing of what is under it is left.
    context.fillStyle = op.color
    context.fillRect(op.box.x, op.box.y, op.box.width, op.box.height)
  } else if (op.tool === 'text') {
    const { height, baseline } = textLine(context, op.size, op.family)
    context.fillStyle = op.color
    context.font = font(op.size, op.family)
    context.textBaseline = 'alphabetic'
    op.text.split('\n').forEach((line, index) => context.fillText(line, op.at.x, op.at.y + index * height + baseline))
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
      const { angle, head, corners } = arrowHead(op.from, op.to, op.width)
      // The line ends inside the head, so that the tip stays sharp.
      path(context, [op.from, { x: op.to.x - head * 0.7 * Math.cos(angle), y: op.to.y - head * 0.7 * Math.sin(angle) }])
      context.beginPath()
      context.moveTo(op.to.x, op.to.y)
      for (const corner of corners) context.lineTo(corner.x, corner.y)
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

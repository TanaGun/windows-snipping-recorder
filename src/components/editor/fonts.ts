// DirectWrite can name a family that the WebView does not know by that name, as "Gill Sans"
// made of "Gill Sans Ultra Bold" alone. Text in it would be drawn in a substitute. Only the
// WebView knows what it can draw, so each family is tried: a name it does not know leaves
// the text to the fallback, whichever that is.

/** The size of a sample of text in a CSS font. */
export type Measure = (font: string) => string

const fallbacks = ['monospace', 'serif']

export function drawable(name: string, measure: Measure) {
  return fallbacks.some((fallback) => measure(`100px ${JSON.stringify(name)}, ${fallback}`) !== measure(`100px ${fallback}`))
}

const known = new Map<string, boolean>()

function canvasMeasure(): Measure {
  const context = new OffscreenCanvas(1, 1).getContext('2d')!
  return (font) => {
    context.font = font
    const { width, actualBoundingBoxAscent, actualBoundingBoxDescent } = context.measureText('mmmwwwiil QR&@ 0123 กขฃญฐ')
    return `${width} ${actualBoundingBoxAscent} ${actualBoundingBoxDescent}`
  }
}

/** The families that text can be drawn in. */
export function drawableFonts<Family extends { name: string }>(families: Family[], measure: Measure = canvasMeasure()): Family[] {
  return families.filter(({ name }) => {
    let can = known.get(name)
    if (can === undefined) known.set(name, can = drawable(name, measure))
    return can
  })
}

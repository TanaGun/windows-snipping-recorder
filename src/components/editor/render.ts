import type { Op } from './paint'

type Rendered = { png: Uint8Array<ArrayBuffer>; width: number; height: number }

/** The edited picture at its own resolution, as PNG data. The worker's memory goes with it. */
export function render(picture: ImageBitmap, ops: Op[]) {
  return new Promise<Rendered>((resolve, reject) => {
    const worker = new Worker(new URL('./render.worker.ts', import.meta.url), { type: 'module' })
    const fail = (reason: string) => { worker.terminate(); reject(reason) }
    worker.onmessage = ({ data }: MessageEvent<Rendered | { error: string }>) => {
      if ('error' in data) fail(data.error)
      else { worker.terminate(); resolve(data) }
    }
    worker.onerror = (event) => fail(event.message || 'the picture could not be drawn')
    try {
      worker.postMessage({ picture, ops })
    } catch (error) {
      fail(error instanceof Error ? error.message : String(error))
    }
  })
}

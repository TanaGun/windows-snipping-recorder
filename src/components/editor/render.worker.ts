// Draws and encodes the finished picture off the page's thread. There the WebView puts PNG
// encoding off until it is idle, which can take seconds.

import { renderPng, type Op } from './paint'

self.onmessage = async ({ data }: MessageEvent<{ picture: ImageBitmap; ops: Op[] }>) => {
  try {
    const result = await renderPng(data.picture, data.ops)
    self.postMessage(result, { transfer: [result.png.buffer] })
  } catch (error) {
    self.postMessage({ error: error instanceof Error ? error.message : String(error) })
  }
}

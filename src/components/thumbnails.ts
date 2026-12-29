/** Thumbnails made at the same time. */
const workers = 3
/** Those that may be kept waiting by Windows beside them. */
const held = 8
/** Thumbnails kept while the page is open, for scrolling back. */
const kept = 200

/** Makes the thumbnails that are asked for, a few at a time, and keeps the latest. One that
 * takes longer than `slow` gives its worker back, so that the others are still made. */
export function createThumbnails(load: (id: number) => Promise<ArrayBuffer>, slow: number) {
  // An empty address is a file without a thumbnail.
  const made = new Map<string, string>()
  const waiting = new Map<string, { id: number; done: Set<(url: string) => void> }>()
  const busy = new Set<string>()
  let closed = false
  // Those Windows has kept waiting do not count.
  let working = 0

  const next = () => {
    if (closed || working >= workers || busy.size >= workers + held) return
    const found = [...waiting].find(([key]) => !busy.has(key))
    if (!found) return
    const [key, job] = found
    busy.add(key)
    working++
    let counted = true
    const free = () => { if (counted) { counted = false; working-- } }
    const late = setTimeout(() => { free(); next() }, slow)
    void load(job.id)
      .then((bytes) => URL.createObjectURL(new Blob([bytes], { type: 'image/png' })), () => '')
      .then((url) => {
        clearTimeout(late)
        free()
        busy.delete(key)
        waiting.delete(key)
        if (closed) { if (url) URL.revokeObjectURL(url); return }
        made.set(key, url)
        job.done.forEach((done) => done(url))
        for (const [oldest, old] of made) {
          if (made.size <= kept) break
          made.delete(oldest)
          if (old) URL.revokeObjectURL(old)
        }
        next()
      })
    next()
  }

  return {
    get: (key: string) => made.get(key),
    /** Returns what takes the request back, for a card that goes out of sight. */
    ask(key: string, id: number, done: (url: string) => void) {
      const job = waiting.get(key) ?? { id, done: new Set() }
      job.done.add(done)
      waiting.set(key, job)
      next()
      return () => {
        job.done.delete(done)
        if (!job.done.size && !busy.has(key)) waiting.delete(key)
      }
    },
    open() { closed = false },
    close() {
      closed = true
      made.forEach((url) => url && URL.revokeObjectURL(url))
      made.clear()
      waiting.clear()
    }
  }
}

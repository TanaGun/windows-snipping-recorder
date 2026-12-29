/** The large picture of one file, at one size of the pane. */
export type ViewJob = { key: string; id: number; width: number; height: number }

/** Rust did not make it, because a newer one was asked for. */
export const superseded = 'superseded'

/** Asks for one large picture at a time, always the latest one wanted: those passed over on
 * the way are never asked for. One that takes longer than `slow` no longer holds up the next,
 * and at most `held` of those are left waiting. Only the answer for what is wanted when it
 * comes is passed on. */
export function createViews<Job extends ViewJob>(
  load: (job: Job) => Promise<ArrayBuffer>,
  done: (job: Job, answer: { bytes: ArrayBuffer } | { error: string }) => void,
  slow: number,
  held = 3
) {
  let wanted: Job | null = null
  let answered = ''
  let closed = false
  let working = false
  const busy = new Set<string>()

  const next = () => {
    const job = wanted
    if (closed || !job || working || job.key === answered || busy.has(job.key) || busy.size > held) return
    busy.add(job.key)
    working = true
    let counted = true
    const free = () => { if (counted) { counted = false; working = false } }
    const late = setTimeout(() => { free(); next() }, slow)
    const end = (answer: { bytes: ArrayBuffer } | { error: string }) => {
      clearTimeout(late)
      free()
      busy.delete(job.key)
      if (!closed && wanted?.key === job.key && !('error' in answer && answer.error === superseded)) {
        answered = job.key
        done(wanted, answer)
      }
      next()
    }
    void load(job).then((bytes) => end({ bytes }), (error) => end({ error: String(error) }))
  }

  return {
    want(job: Job | null) {
      wanted = job
      next()
    },
    /** What was answered is asked for again when it is wanted. */
    forget() {
      answered = ''
      next()
    },
    open() { closed = false },
    close() {
      closed = true
      wanted = null
      answered = ''
    }
  }
}

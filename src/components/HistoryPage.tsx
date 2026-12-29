import { useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { ArrowLeft, Check, ChevronLeft, ChevronRight, Clock, Copy, FolderOpen, Image, ImageOff, OctagonX, Pencil, Play, RefreshCw, Trash2, TriangleAlert, Video, X } from 'lucide-react'
import { createThumbnails } from './thumbnails'
import { createViews, type ViewJob } from './views'
import './history.css'

type Kind = 'picture' | 'video'
type Entry = { id: number; name: string; kind: Kind; modified: number; size: number }
type Listing = { entries: Entry[]; notices: string[] }
type Filter = 'all' | Kind

/** The height of a row of the grid, as in history.css, with the gap below it. */
const rowHeight = 174
const columns = 2
/** Rows kept ready above and below what is seen. */
const around = 2
/** How long Windows may take before the page says that it is waiting. */
const slow = 10_000
/** How long one picture may hold up the next. */
const patience = 1_000
/** Larger pictures are not edited, as the preview window has it. */
const editable = (width: number, height: number) => width * height <= 50_000_000 && width <= 32_767 && height <= 32_767

const filters: [Filter, string][] = [['all', 'All'], ['picture', 'Pictures'], ['video', 'Videos']]

const two = (value: number) => String(value).padStart(2, '0')
const dateTime = (modified: number) => {
  const at = new Date(modified)
  return `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())} ${two(at.getHours())}:${two(at.getMinutes())}`
}
const sizeText = (bytes: number) => bytes < 1024 ? `${bytes} B`
  : bytes < 1024 * 1024 ? `${Math.round(bytes / 1024)} KB`
  : bytes < 1024 ** 3 ? `${(bytes / 1024 ** 2).toFixed(1)} MB`
  : `${(bytes / 1024 ** 3).toFixed(2)} GB`

type Verb = 'open' | 'edit' | 'play' | 'copy' | 'reveal' | 'delete'
/** Something asked of Windows that it has not answered. */
type Task = { key: string; verb: Verb; id: number; name: string; shown: boolean; late: boolean; note: string; cancelled?: boolean }
const doing: Record<Verb, string> = { open: 'Opening', edit: 'Opening', play: 'Playing', copy: 'Copying', reveal: 'Showing', delete: 'Deleting' }
const failures: Record<Verb, string> = { open: 'Not opened', edit: 'Not opened', play: 'Not played', copy: 'Not copied', reveal: 'Could not show the file', delete: 'Not deleted' }

// Outside the page, which can be closed and opened again while Windows has not answered.
let store = { tasks: [] as Task[], error: '', status: '', changed: 0 }
const listeners = new Set<() => void>()
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener) } }
const update = (change: Partial<typeof store>) => { store = { ...store, ...change }; listeners.forEach((listener) => listener()) }
const amend = (key: string, change: Partial<Task>) => update({ tasks: store.tasks.map((task) => task.key === key ? { ...task, ...change } : task) })

/** Does one thing with one file, unless that is being done already. True if it worked. */
async function run(verb: Verb, entry: Entry) {
  const key = `${verb}:${entry.id}`
  if (store.tasks.some((task) => task.key === key)) return false
  // Said only if it takes a moment; a row being deleted says so at once.
  update({ error: '', status: '', tasks: [...store.tasks, { key, verb, id: entry.id, name: entry.name, shown: false, late: false, note: '' }] })
  const timers = [setTimeout(() => amend(key, { shown: true }), 700), setTimeout(() => amend(key, { late: true }), slow)]
  const finish = (change: Partial<typeof store>) => {
    timers.forEach(clearTimeout)
    update({ ...change, tasks: store.tasks.filter((task) => task.key !== key) })
  }
  try {
    await invoke(`history_${verb === 'edit' ? 'open' : verb}`, verb === 'edit' ? { id: entry.id, edit: true } : { id: entry.id })
    finish(verb === 'delete' ? { status: `Moved ${entry.name} to the Recycle Bin`, changed: store.changed + 1 }
      : verb === 'copy' ? { status: `Copied ${entry.name} to the clipboard` } : {})
    return true
  } catch (error) {
    // What is gone leaves the list.
    // With an earlier deletion still waiting, the file may yet be deleted.
    const failure = String(error).includes('still waiting') ? 'Delete' : failures[verb]
    finish({ error: `${failure}: ${String(error)}`, changed: store.changed + 1 })
    return false
  }
}

async function cancelDeletion(task: Task) {
  const cancelled = await invoke<boolean>('history_cancel_delete', { id: task.id }).catch(() => false)
  amend(task.key, { cancelled, note: cancelled
    ? `The deletion of ${task.name} is cancelled, and the file stays. Windows has not let go of the request yet.`
    : `The deletion of ${task.name} can no longer be cancelled. Still waiting for Windows.` })
}

const waitingText = (task: Task) => task.note || (!task.late ? `${doing[task.verb]} ${task.name}…`
  : `${doing[task.verb]} ${task.name}: Windows has not answered yet. The file may be open in another program: close it there, or close that program, and the result appears here. You can go on with other files.${task.verb === 'delete' ? ' The file is still deleted when Windows answers, unless you cancel.' : ''}`)

const loadThumbnail = (id: number) => invoke<ArrayBuffer>('history_thumbnail', { id })

const fileKey = (entry: Entry) => `${entry.id}:${entry.modified}:${entry.size}`

type Thumbnails = ReturnType<typeof createThumbnails>

/** The address of a thumbnail: undefined while it is made, empty if there is none. */
function useThumbnail(entry: Entry, thumbnails: Thumbnails) {
  const key = fileKey(entry)
  const [made, setMade] = useState({ key, url: thumbnails.get(key) })
  useEffect(() => {
    const known = thumbnails.get(key)
    setMade({ key, url: known })
    if (known === undefined) return thumbnails.ask(key, entry.id, (url) => setMade({ key, url }))
  }, [key])
  return made.key === key ? made.url : thumbnails.get(key)
}

function Thumbnail({ entry, thumbnails }: { entry: Entry; thumbnails: Thumbnails }) {
  const url = useThumbnail(entry, thumbnails)
  const [broken, setBroken] = useState('')
  const Icon = entry.kind === 'video' ? Video : url === undefined ? Image : ImageOff
  const shown = !!url && broken !== url
  return <div className="history-thumbnail" aria-hidden="true">
    {shown ? <img src={url} alt="" onError={() => setBroken(url)}/> : <span className={url === undefined ? 'waiting' : 'placeholder'}><Icon size={24}/></span>}
    {entry.kind === 'video' && shown && <span className="video-mark"><Play size={12}/></span>}
  </div>
}

/** What the large pane shows of a file: its picture, or why there is none. */
type View = { file: string; url: string; width: number; height: number; error: string }
type Job = ViewJob & { file: string }

// Eight bytes of the size of the file in pixels, then the PNG.
const loadView = ({ id, width, height }: Job) => invoke<ArrayBuffer>('history_view', { id, width, height })

function Stage({ entry, thumbnails, again, onView, onPlay }: {
  entry: Entry; thumbnails: Thumbnails; again: number; onView: (view: View) => void; onPlay: () => void
}) {
  const thumbnail = useThumbnail(entry, thumbnails)
  const [view, setView] = useState<View | null>(null)
  const [room, setRoom] = useState<[number, number] | null>(null)
  const box = useRef<HTMLDivElement>(null)
  const file = fileKey(entry)
  const [views] = useState(() => createViews<Job>(loadView, ({ file }, answer) => {
    if ('error' in answer) { setView({ file, url: '', width: 0, height: 0, error: answer.error }); return }
    const size = new DataView(answer.bytes, 0, 8)
    const url = URL.createObjectURL(new Blob([answer.bytes.slice(8)], { type: 'image/png' }))
    setView({ file, url, width: size.getUint32(0, true), height: size.getUint32(4, true), error: '' })
  }, patience))

  // In screen pixels. While the window is being sized, not for every step of it.
  useLayoutEffect(() => {
    const element = box.current!
    let timer = 0
    const measure = () => {
      const dpr = window.devicePixelRatio
      setRoom([Math.max(1, Math.round(element.clientWidth * dpr)), Math.max(1, Math.round(element.clientHeight * dpr))])
    }
    measure()
    const observer = new ResizeObserver(() => { window.clearTimeout(timer); timer = window.setTimeout(measure, 150) })
    observer.observe(element)
    return () => { observer.disconnect(); window.clearTimeout(timer) }
  }, [])

  useEffect(() => {
    views.open()
    return () => views.close()
  }, [])
  useEffect(() => {
    if (room) views.want({ key: `${file}:${room[0]}x${room[1]}`, file, id: entry.id, width: room[0], height: room[1] })
  }, [file, room?.[0], room?.[1]])
  // After Refresh, what could not be shown is tried again.
  useEffect(() => { if (view?.error) { setView(null); views.forget() } }, [again])

  // The address is let go of when another takes its place.
  useEffect(() => () => { if (view?.url) URL.revokeObjectURL(view.url) }, [view?.url])
  const current = view?.file === file ? view : null
  useEffect(() => { if (current) onView(current) }, [current])
  const [broken, setBroken] = useState('')

  const video = entry.kind === 'video'
  const dpr = window.devicePixelRatio
  const failed = current && (current.error || (broken === current.url ? 'The picture cannot be shown.' : ''))
  return <>
    <div className="history-picture" ref={box}>
      {failed ? <div className="history-problem" role="status"><ImageOff size={30}/><p>{failed}</p></div>
        : current ? <img className={video ? 'large still' : 'large'} src={current.url} alt={video ? `Still picture of ${entry.name}` : entry.name} onError={() => setBroken(current.url)}
            // One pixel of the file to one screen pixel at most.
            style={video ? undefined : { maxWidth: `min(100%, ${current.width / dpr}px)`, maxHeight: `min(100%, ${current.height / dpr}px)` }}/>
        : thumbnail ? <img className="large coming" src={thumbnail} alt=""/>
        : <div className="history-problem"><Image size={30}/><p>Loading…</p></div>}
    </div>
    {video && <button className="big-play" aria-label="Play this video" title="Play in the Windows default player" onClick={onPlay}><Play size={30}/></button>}
  </>
}

/** `changes` counts up when a new file was saved. */
export function HistoryPage({ changes, onBack }: { changes: string; onBack: () => void }) {
  const [listing, setListing] = useState<Listing | null>(null)
  const [filter, setFilter] = useState<Filter>('all')
  const { tasks, error, status, changed } = useSyncExternalStore(subscribe, () => store)
  const setError = (error: string) => update({ error })
  const deleting = (entry: Entry) => tasks.some((task) => task.key === `delete:${entry.id}`)
  const [asking, setAsking] = useState<Entry | null>(null)
  const [view, setView] = useState({ top: 0, height: 600 })
  // The chosen file, whose card stays in the page while it is out of sight.
  const [current, setCurrent] = useState(0)
  // Where it was, for the one that takes its place when it is gone.
  const place = useRef(0)
  const [seen, setSeen] = useState<View | null>(null)
  const [again, setAgain] = useState(0)
  const [thumbnails] = useState(() => createThumbnails(loadThumbnail, patience))
  const list = useRef<HTMLDivElement>(null)
  const wanted = useRef<number | null>(null)

  const latest = useRef(0)
  const refresh = useCallback(async () => {
    const request = ++latest.current
    try {
      const result = await invoke<Listing>('history_list')
      if (request === latest.current) setListing(result)
    } catch (error) {
      setError(`The history cannot be shown: ${String(error)}`)
    }
  }, [])

  // Also when the window gets the focus again, as after saving in the preview window.
  useEffect(() => { void refresh() }, [changes, changed])
  useEffect(() => {
    thumbnails.open()
    const focused = () => void refresh()
    window.addEventListener('focus', focused)
    return () => {
      window.removeEventListener('focus', focused)
      thumbnails.close()
      // Seen. An answer that comes later is kept for the next time.
      update({ error: '', status: '' })
      void invoke('history_close')
    }
  }, [])

  useLayoutEffect(() => {
    const element = list.current!
    const measure = () => setView({ top: element.scrollTop, height: element.clientHeight })
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [])

  const all = listing?.entries ?? []
  const entries = filter === 'all' ? all : all.filter((entry) => entry.kind === filter)

  const found = entries.findIndex((entry) => entry.id === current)
  // The newest at first. After a deletion, the one that moved into its place.
  const at = found >= 0 ? found : Math.max(0, Math.min(place.current, entries.length - 1))
  const chosen: Entry | undefined = entries[at]
  useLayoutEffect(() => {
    if (!chosen) return
    place.current = at
    if (chosen.id !== current) setCurrent(chosen.id)
  })

  const rows = Math.ceil(entries.length / columns)
  const first = Math.max(0, Math.floor(view.top / rowHeight) - around) * columns
  const last = Math.min(entries.length, (Math.ceil((view.top + view.height) / rowHeight) + around) * columns)
  const shown = Array.from({ length: Math.max(0, last - first) }, (_, index) => first + index)
  if (chosen && (at < first || at >= last)) shown[at < first ? 'unshift' : 'push'](at)

  /** Scrolls so that the card at `index` is seen, also when it is not in the page yet. */
  const showCard = (index: number) => {
    const element = list.current!
    const top = Math.floor(index / columns) * rowHeight, padding = 10
    if (top < element.scrollTop) element.scrollTop = top
    else if (top + rowHeight + padding > element.scrollTop + element.clientHeight) element.scrollTop = top + rowHeight + padding - element.clientHeight
  }
  /** Chooses the file at `index`, and with `focus` puts the keyboard on its card. */
  const go = (index: number, focus: boolean) => {
    const to = Math.max(0, Math.min(entries.length - 1, index))
    const entry = entries[to]
    if (!entry) return
    if (focus) wanted.current = entry.id
    place.current = to
    setCurrent(entry.id)
    showCard(to)
  }
  useLayoutEffect(() => {
    if (wanted.current === null) return
    const card = list.current?.querySelector<HTMLElement>(`[data-id="${wanted.current}"]`)
    if (!card) return
    wanted.current = null
    card.focus({ preventScroll: true })
  })

  const open = (entry: Entry) => run(entry.kind === 'picture' ? 'open' : 'play', entry)
  const edit = (entry: Entry) => run('edit', entry)
  const copy = (entry: Entry) => run('copy', entry)
  const reveal = (entry: Entry) => run('reveal', entry)
  // Not asked again while it is being deleted.
  const ask = (entry: Entry) => { if (!deleting(entry)) setAsking(entry) }

  const cancel = () => {
    const entry = asking
    setAsking(null)
    if (entry) wanted.current = entry.id
  }
  const remove = async (entry: Entry) => {
    setAsking(null)
    // The keyboard stays on the card if it is not deleted.
    wanted.current = entry.id
    if (!await run('delete', entry)) return
    // A late answer does not take the keyboard from somewhere else.
    const focused = document.activeElement
    if (focused === document.body || focused?.closest('li')?.getAttribute('data-id') === String(entry.id)) refocus.current = entry.id
  }
  // Once the deleted one has left the list, the keyboard goes to the one now chosen.
  const refocus = useRef<number | null>(null)
  useLayoutEffect(() => {
    if (refocus.current === null || !chosen || entries.some((entry) => entry.id === refocus.current)) return
    refocus.current = null
    wanted.current = chosen.id
    showCard(at)
    setView((view) => ({ ...view }))
  })

  const keys = (event: React.KeyboardEvent) => {
    if (event.ctrlKey || event.altKey || event.metaKey || !chosen) return
    const card = (event.target as Element).closest('li')
    const page = Math.max(1, Math.floor(view.height / rowHeight)) * columns
    const down = (step: number) => at + step < entries.length ? at + step
      // The last row may not be full.
      : Math.floor(at / columns) < rows - 1 ? entries.length - 1 : at
    const up = (step: number) => at - step >= 0 ? at - step : at % columns
    const steps: Record<string, () => number> = {
      ArrowLeft: () => at - 1, ArrowRight: () => at + 1, ArrowUp: () => up(columns), ArrowDown: () => down(columns),
      PageUp: () => up(page), PageDown: () => down(page), Home: () => 0, End: () => entries.length - 1
    }
    if (event.key in steps) go(steps[event.key](), !!card)
    else if (event.repeat) return
    else if (event.key === 'Delete') ask(chosen)
    // Enter on a button presses the button.
    else if (event.key === 'Enter' && card) void open(chosen)
    else return
    event.preventDefault()
  }

  const chooseFilter = (next: Filter) => {
    const kept = chosen && (next === 'all' || chosen.kind === next)
    setFilter(next)
    update({ status: '' })
    place.current = 0
    if (!kept) setCurrent(0)
    list.current!.scrollTop = 0
    setView((view) => ({ ...view, top: 0 }))
  }

  const nothing = filter === 'picture' ? 'No pictures' : filter === 'video' ? 'No videos' : 'No pictures or videos yet'
  const kindName = (entry: Entry) => entry.kind === 'picture' ? 'Picture' : 'Video'
  const deletingText = (entry: Entry) => tasks.some((task) => task.key === `delete:${entry.id}` && task.cancelled) ? 'Waiting for Windows…' : 'Deleting…'
  const known = chosen && seen?.file === fileKey(chosen) && seen.width ? seen : null
  const large = known && !editable(known.width, known.height)

  return <section className="history" aria-labelledby="history-title">
    <div className="history-head" inert={!!asking}>
      <button className="plain-button" onClick={onBack}><ArrowLeft size={14}/> Back</button>
      <h1 id="history-title">History</h1>
      <div className="history-filter" role="group" aria-label="Show">
        {filters.map(([value, label]) => <button key={value} aria-pressed={filter === value} onClick={() => chooseFilter(value)}>{label}</button>)}
      </div>
      <span className="history-count" role="status">{status || (listing ? `${entries.length} ${entries.length === 1 ? 'file' : 'files'}` : 'Reading…')}</span>
      <button className="plain-button history-refresh" onClick={() => { update({ error: '', status: '' }); setAgain((again) => again + 1); void refresh() }}><RefreshCw size={14}/> Refresh</button>
    </div>
    {listing?.notices.map((notice) => <div key={notice} className="history-notice" role="alert"><TriangleAlert size={16}/><span>{notice}</span></div>)}
    {error && <div className="history-notice error" role="alert"><OctagonX size={16}/><span>{error}</span><button aria-label="Dismiss message" title="Dismiss" onClick={() => setError('')}><X size={14}/></button></div>}
    {tasks.some((task) => task.shown) && <div className="history-waiting" role="status" inert={!!asking}>
      {tasks.filter((task) => task.shown).map((task) => <div key={task.key} className={`history-wait ${task.late ? 'late' : ''}`}><Clock size={16}/><span>{waitingText(task)}</span>
        {task.verb === 'delete' && task.late && !task.note && <button className="plain-button" onClick={() => void cancelDeletion(task)}>Cancel deletion</button>}
      </div>)}
    </div>}
    <div className="history-split" inert={!!asking} onKeyDown={keys}>
      <div className="history-list" ref={list} onScroll={(event) => { const element = event.currentTarget; setView({ top: element.scrollTop, height: element.clientHeight }) }}>
        {listing && !entries.length && <div className="history-empty"><Image size={28}/><p>{nothing}</p><small>Captures and recordings in your save folders appear here.</small></div>}
        <ul style={{ height: rows * rowHeight }} role="listbox" aria-label="Saved files, newest first">
          {shown.map((index) => {
            const entry = entries[index]
            const about = `${kindName(entry)}, ${dateTime(entry.modified)}, ${sizeText(entry.size)}`
            const on = index === at
            // Tab goes to the chosen one only; the arrow keys change it.
            return <li key={entry.id} data-id={entry.id} className={on ? 'chosen' : ''} style={{ top: Math.floor(index / columns) * rowHeight, left: index % columns ? 'calc(50% + 5px)' : 0 }}
              role="option" aria-selected={on} aria-setsize={entries.length} aria-posinset={index + 1} aria-label={`${entry.name}. ${about}${deleting(entry) ? `. ${deletingText(entry)}` : ''}`}
              tabIndex={on ? 0 : -1} title={entry.name}
              onClick={() => go(index, true)} onDoubleClick={() => void open(entry)}>
              <Thumbnail entry={entry} thumbnails={thumbnails}/>
              {on && <span className="tick" aria-hidden="true"><Check size={13}/></span>}
              <b>{entry.name}</b>
              <small>{deleting(entry) ? deletingText(entry) : dateTime(entry.modified)}</small>
            </li>
          })}
        </ul>
      </div>
      <div className="history-view" role="region" aria-label="The chosen file">
        {chosen && <>
          <div className="history-stage">
            <Stage entry={chosen} thumbnails={thumbnails} again={again} onView={setSeen} onPlay={() => void open(chosen)}/>
            <button className="step back" aria-label="Previous file" title="Previous (Left arrow)" aria-disabled={at === 0} onClick={() => go(at - 1, false)}><ChevronLeft size={18}/></button>
            <button className="step on" aria-label="Next file" title="Next (Right arrow)" aria-disabled={at >= entries.length - 1} onClick={() => go(at + 1, false)}><ChevronRight size={18}/></button>
          </div>
          <div className="history-foot">
            <div className="history-about">
              <b title={chosen.name}>{chosen.name}</b>
              <small>{[deleting(chosen) ? deletingText(chosen) : '', dateTime(chosen.modified), known ? `${known.width} × ${known.height} px` : '', sizeText(chosen.size)].filter(Boolean).join(' · ')}</small>
            </div>
            <div className="history-actions">
              {chosen.kind === 'picture' ? <>
                <button className="copy-button" aria-label={`Edit ${chosen.name}`} title={large ? 'Too large to edit' : 'Open in the preview window with the editor'} disabled={!!large} onClick={() => void edit(chosen)}><Pencil size={14}/> Edit</button>
                <button className="plain-button" aria-label={`Copy ${chosen.name}`} title="Copy the picture" onClick={() => void copy(chosen)}><Copy size={14}/> Copy</button>
              </> : <button className="copy-button" aria-label={`Play ${chosen.name}`} title="Play in the Windows default player" onClick={() => void open(chosen)}><Play size={14}/> Play</button>}
              <button className="plain-button" aria-label={`Show ${chosen.name} in folder`} title="Show in folder" onClick={() => void reveal(chosen)}><FolderOpen size={15}/></button>
              <button className="plain-button danger" aria-label={`Delete ${chosen.name}`} title="Delete" aria-disabled={deleting(chosen)} onClick={() => ask(chosen)}><Trash2 size={15}/></button>
            </div>
          </div>
        </>}
      </div>
    </div>
    {asking && <div className="history-ask" role="alertdialog" aria-modal="true" aria-labelledby="delete-title" aria-describedby="delete-text"
      // A click beside the buttons does not take the keyboard out of the question.
      onMouseDown={(event) => { if (!(event.target as Element).closest('button')) event.preventDefault() }}
      onKeyDown={(event) => {
        if (event.key === 'Escape') cancel()
        // The keyboard stays in the question.
        else if (event.key === 'Tab') {
          const buttons = [...event.currentTarget.querySelectorAll('button')]
          buttons[(buttons.indexOf(document.activeElement as HTMLButtonElement) + 1) % buttons.length].focus()
        } else return
        event.preventDefault()
      }}>
      <div>
        <h2 id="delete-title">Delete this {asking.kind === 'picture' ? 'picture' : 'video'}?</h2>
        <p id="delete-text"><b>{asking.name}</b> will be moved to the Recycle Bin.</p>
        <div>
          <button className="plain-button" autoFocus onClick={cancel}>Cancel</button>
          <button className="delete-button" onClick={() => void remove(asking)}><Trash2 size={14}/> Delete</button>
        </div>
      </div>
    </div>}
  </section>
}

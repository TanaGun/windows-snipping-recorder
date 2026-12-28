import { useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { ArrowLeft, Clock, Copy, ExternalLink, FolderOpen, Image, ImageOff, OctagonX, Play, RefreshCw, Trash2, TriangleAlert, Video, X } from 'lucide-react'
import { createThumbnails } from './thumbnails'
import './history.css'

type Kind = 'picture' | 'video'
type Entry = { id: number; name: string; kind: Kind; modified: number; size: number }
type Listing = { entries: Entry[]; notices: string[] }
type Filter = 'all' | Kind

/** The height of a row, as in history.css, with the gap below it. */
const rowHeight = 76
/** Rows kept ready above and below what is seen. */
const around = 3
/** How long Windows may take before the page says that it is waiting. */
const slow = 10_000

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

type Verb = 'open' | 'play' | 'copy' | 'reveal' | 'delete'
/** Something asked of Windows that it has not answered. */
type Task = { key: string; verb: Verb; id: number; name: string; shown: boolean; late: boolean; note: string; cancelled?: boolean }
const doing: Record<Verb, string> = { open: 'Opening', play: 'Playing', copy: 'Copying', reveal: 'Showing', delete: 'Deleting' }
const failures: Record<Verb, string> = { open: 'Not opened', play: 'Not played', copy: 'Not copied', reveal: 'Could not show the file', delete: 'Not deleted' }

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
    await invoke(`history_${verb}`, { id: entry.id })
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

function Thumbnail({ entry, thumbnails }: { entry: Entry; thumbnails: ReturnType<typeof createThumbnails> }) {
  const key = `${entry.id}:${entry.modified}:${entry.size}`
  const [url, setUrl] = useState(() => thumbnails.get(key))
  const [broken, setBroken] = useState(false)
  useEffect(() => {
    setBroken(false)
    const known = thumbnails.get(key)
    setUrl(known)
    if (known === undefined) return thumbnails.ask(key, entry.id, setUrl)
  }, [key])
  const Icon = entry.kind === 'video' ? Video : url === undefined ? Image : ImageOff
  return <div className="history-thumbnail" aria-hidden="true">
    {url && !broken ? <img src={url} alt="" onError={() => setBroken(true)}/> : <span className={url === undefined ? 'waiting' : 'placeholder'}><Icon size={22}/></span>}
    {entry.kind === 'video' && url && !broken && <span className="video-mark"><Play size={11}/></span>}
  </div>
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
  // The row with the keyboard, which stays in the page while it is out of sight.
  const [current, setCurrent] = useState(0)
  const [thumbnails] = useState(() => createThumbnails(loadThumbnail, slow))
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

  const first = Math.max(0, Math.floor(view.top / rowHeight) - around)
  const last = Math.min(entries.length, Math.ceil((view.top + view.height) / rowHeight) + around)
  const shown = Array.from({ length: Math.max(0, last - first) }, (_, index) => first + index)
  const focused = entries.findIndex((entry) => entry.id === current)
  if (focused >= 0 && (focused < first || focused >= last)) shown[focused < first ? 'unshift' : 'push'](focused)

  /** Puts the keyboard on the row at `index`. */
  const go = (index: number) => {
    const entry = entries[Math.max(0, Math.min(entries.length - 1, index))]
    if (!entry) return
    wanted.current = entry.id
    setCurrent(entry.id)
  }
  useLayoutEffect(() => {
    if (wanted.current === null) return
    const row = list.current?.querySelector<HTMLElement>(`[data-id="${wanted.current}"]`)
    if (!row) return
    wanted.current = null
    row.focus()
    row.scrollIntoView({ block: 'nearest' })
  })

  const open = (entry: Entry) => run(entry.kind === 'picture' ? 'open' : 'play', entry)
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
    // The keyboard stays on the row if it is not deleted.
    wanted.current = entry.id
    const index = entries.findIndex((other) => other.id === entry.id)
    const neighbour = entries[index + 1] ?? entries[index - 1]
    if (!await run('delete', entry) || !neighbour) return
    // A late answer does not take the keyboard from somewhere else.
    const at = document.activeElement?.closest('li')?.getAttribute('data-id')
    if (document.activeElement === document.body || at === String(entry.id)) { wanted.current = neighbour.id; setCurrent(neighbour.id) }
  }

  const keys = (event: React.KeyboardEvent, entry: Entry, index: number) => {
    if (event.ctrlKey || event.altKey || event.metaKey) return
    const page = Math.max(1, Math.floor(view.height / rowHeight) - 1)
    const steps: Record<string, number> = { ArrowUp: index - 1, ArrowDown: index + 1, PageUp: index - page, PageDown: index + page, Home: 0, End: entries.length - 1 }
    if (event.key in steps) go(steps[event.key])
    else if (event.repeat) return
    else if (event.key === 'Delete') ask(entry)
    // Enter on a button presses the button.
    else if (event.key === 'Enter' && event.target === event.currentTarget) void open(entry)
    else return
    event.preventDefault()
  }

  const chooseFilter = (next: Filter) => {
    setFilter(next)
    update({ status: '' })
    list.current!.scrollTop = 0
    setView((view) => ({ ...view, top: 0 }))
  }

  const nothing = filter === 'picture' ? 'No pictures' : filter === 'video' ? 'No videos' : 'No pictures or videos yet'

  return <section className="history" aria-labelledby="history-title">
    <div className="history-head" inert={!!asking}>
      <button className="plain-button" onClick={onBack}><ArrowLeft size={14}/> Back</button>
      <h1 id="history-title">History</h1>
      <div className="history-filter" role="group" aria-label="Show">
        {filters.map(([value, label]) => <button key={value} aria-pressed={filter === value} onClick={() => chooseFilter(value)}>{label}</button>)}
      </div>
      <span className="history-count" role="status">{status || (listing ? `${entries.length} ${entries.length === 1 ? 'file' : 'files'}` : 'Reading…')}</span>
      <button className="plain-button" onClick={() => { update({ error: '', status: '' }); void refresh() }}><RefreshCw size={14}/> Refresh</button>
    </div>
    {listing?.notices.map((notice) => <div key={notice} className="history-notice" role="alert"><TriangleAlert size={16}/><span>{notice}</span></div>)}
    {error && <div className="history-notice error" role="alert"><OctagonX size={16}/><span>{error}</span><button aria-label="Dismiss message" title="Dismiss" onClick={() => setError('')}><X size={14}/></button></div>}
    {tasks.some((task) => task.shown) && <div className="history-waiting" role="status" inert={!!asking}>
      {tasks.filter((task) => task.shown).map((task) => <div key={task.key} className={`history-wait ${task.late ? 'late' : ''}`}><Clock size={16}/><span>{waitingText(task)}</span>
        {task.verb === 'delete' && task.late && !task.note && <button className="plain-button" onClick={() => void cancelDeletion(task)}>Cancel deletion</button>}
      </div>)}
    </div>}
    <div className="history-list" ref={list} inert={!!asking} onScroll={(event) => { const element = event.currentTarget; setView({ top: element.scrollTop, height: element.clientHeight }) }}>
      {listing && !entries.length && <div className="history-empty"><Image size={28}/><p>{nothing}</p><small>Captures and recordings in your save folders appear here.</small></div>}
      <ul style={{ height: entries.length * rowHeight }} aria-label="Saved files, newest first">
        {shown.map((index) => {
          const entry = entries[index]
          const about = `${entry.kind === 'picture' ? 'Picture' : 'Video'}, ${dateTime(entry.modified)}, ${sizeText(entry.size)}`
          // Tab goes through one row only; the arrow keys change the row.
          const tab = entry.id === current || (focused < 0 && index === first) ? 0 : -1
          return <li key={entry.id} data-id={entry.id} style={{ top: index * rowHeight }} aria-setsize={entries.length} aria-posinset={index + 1} aria-label={`${entry.name}. ${about}`}
            tabIndex={tab}
            onFocus={() => setCurrent(entry.id)} onKeyDown={(event) => keys(event, entry, index)} onDoubleClick={(event) => { if (!(event.target as Element).closest('button')) void open(entry) }}>
            <Thumbnail entry={entry} thumbnails={thumbnails}/>
            <div className="history-about">
              <b title={entry.name}>{entry.name}</b>
              <small>{deleting(entry) ? `${tasks.some((task) => task.key === `delete:${entry.id}` && task.cancelled) ? 'Waiting for Windows…' : 'Deleting…'} · ${about}` : about}</small>
            </div>
            <div className="history-actions">
              {entry.kind === 'picture' ? <>
                <button tabIndex={tab} className="plain-button" aria-label={`Open ${entry.name}`} title="Open in the preview window" onClick={() => void open(entry)}><ExternalLink size={14}/> Open</button>
                <button tabIndex={tab} className="plain-button" aria-label={`Copy ${entry.name}`} title="Copy the picture" onClick={() => void copy(entry)}><Copy size={14}/> Copy</button>
              </> : <button tabIndex={tab} className="plain-button" aria-label={`Play ${entry.name}`} title="Play in the Windows default player" onClick={() => void open(entry)}><Play size={14}/> Play</button>}
              <button tabIndex={tab} className="plain-button" aria-label={`Show ${entry.name} in folder`} title="Show in folder" onClick={() => void reveal(entry)}><FolderOpen size={14}/></button>
              <button tabIndex={tab} className="plain-button" aria-label={`Delete ${entry.name}`} title="Delete" aria-disabled={deleting(entry)} onClick={() => ask(entry)}><Trash2 size={14}/></button>
            </div>
          </li>
        })}
      </ul>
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

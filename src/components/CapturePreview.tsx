import { useEffect, useRef, useState } from 'react'
import { Channel, convertFileSrc, invoke } from '@tauri-apps/api/core'
import { Check, Copy, Download, FolderOpen, OctagonX, Pencil, Save, TriangleAlert, X } from 'lucide-react'
import { EditorSheet, type SheetHandle } from './editor/EditorSheet'
import { cropOf, current, colors, type Op, type Tool } from './editor/paint'
import { render } from './editor/render'
import { Toolbar } from './editor/Toolbar'
import './editor/editor.css'

type Shot = { id: number; path: string; width: number; height: number; notices: string[]; copied: boolean }
/** What Rust says. */
type Message =
  | { kind: 'shot'; shot: Shot | null }
  | { kind: 'ask' }
  | { kind: 'flush' }
  | { kind: 'notice'; text: string }
type Command = Exclude<Message, { kind: 'shot' }>
type Saved = { path: string; message: string }

// Larger pictures are not edited: drawing them takes too much memory.
const maxPixels = 50_000_000
const maxSide = 32_767

export function CapturePreview() {
  // Null while hidden, so that the picture's memory is released.
  const [shot, setShot] = useState<Shot | null>(null)
  const command = useRef<(command: Command) => void>(() => {})

  useEffect(() => {
    const channel = new Channel<Message>()
    channel.onmessage = (message) => {
      if (message.kind === 'shot') setShot(message.shot)
      else command.current(message)
    }
    void invoke('preview_listen', { channel })
    // Reloading would lose the edits, and printing or saving the page is of no use here.
    const block = (event: Event) => { if (!(event.target instanceof HTMLTextAreaElement)) event.preventDefault() }
    const keys = (event: KeyboardEvent) => {
      if (event.key === 'F5' || (event.ctrlKey && ['KeyR', 'KeyP', 'KeyS'].includes(event.code))) event.preventDefault()
    }
    window.addEventListener('contextmenu', block)
    window.addEventListener('keydown', keys)
    return () => { window.removeEventListener('contextmenu', block); window.removeEventListener('keydown', keys) }
  }, [])

  // A new picture starts without the messages of the one before.
  return shot && <Picture key={shot.id} shot={shot} command={command}/>
}

function Picture({ shot, command }: { shot: Shot; command: React.RefObject<(command: Command) => void> }) {
  const [copied, setCopied] = useState(shot.copied)
  const [copying, setCopying] = useState(false)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState('')
  const [notice, setNotice] = useState('')
  const [savedFile, setSavedFile] = useState<Saved | null>(null)
  const [hideSaved, setHideSaved] = useState(false)
  const [asking, setAsking] = useState(false)
  const busy = useRef(false)
  // A Save under way, which a new capture or Quit must not do a second time.
  const writing = useRef<Promise<unknown>>(Promise.resolve())

  // The picture being edited; null in the plain preview.
  const [base, setBase] = useState<ImageBitmap | null>(null)
  const opening = useRef(false)
  // Kept in refs, so that a command of Rust sees the latest at once.
  const history = useRef<{ done: Op[]; undone: Op[]; saved: Op[] }>({ done: [], undone: [], saved: [] })
  const pending = useRef(false)
  const [, setVersion] = useState(0)
  const [tool, setTool] = useState<Tool | null>('pen')
  const [color, setColor] = useState<string>(colors[0][1])
  const [level, setLevel] = useState(1)
  const sheet = useRef<SheetHandle>(null)

  const ops = current(history.current.done)
  const tooLarge = shot.width * shot.height > maxPixels ? 'over 50 million pixels'
    : shot.width > maxSide || shot.height > maxSide ? `a side over ${maxSide} pixels` : ''
  const unsaved = () => {
    const now = current(history.current.done), { saved } = history.current
    return pending.current || (now.length > 0 && (now.length !== saved.length || now.some((op, i) => op !== saved[i])))
  }

  // Rust must know before the next capture or Quit.
  const reported = useRef(false)
  // Asked to save by Rust, which then waits for that save and no other word.
  const flushing = useRef(false)
  const report = () => {
    const dirty = unsaved()
    if (flushing.current || dirty === reported.current) return
    reported.current = dirty
    void invoke('preview_dirty', { id: shot.id, dirty })
  }
  const changed = () => {
    setVersion((version) => version + 1)
    setCopied(false)
    report()
  }
  const add = (op: Op) => {
    history.current.done = [...history.current.done, op]
    history.current.undone = []
    changed()
  }
  const step = (back: boolean) => {
    sheet.current?.finish()
    const { done, undone } = history.current
    const op = (back ? done : undone).at(-1)
    if (!op) return
    history.current.done = back ? done.slice(0, -1) : [...done, op]
    history.current.undone = back ? [...undone, op] : undone.slice(0, -1)
    changed()
  }

  // The window appears once the picture is there, or cannot be.
  const ready = () => void invoke('preview_ready', { id: shot.id })
  const close = () => void invoke('close_preview')
  /** Ends what is in progress, then closes or asks. */
  const leave = () => {
    sheet.current?.finish()
    if (unsaved()) setAsking(true)
    else close()
  }

  const edit = async () => {
    if (tooLarge || opening.current) return
    opening.current = true
    setError('')
    try {
      const response = await fetch(convertFileSrc(shot.path))
      if (!response.ok) throw new Error('the file cannot be read')
      const picture = await createImageBitmap(await response.blob(), { colorSpaceConversion: 'none' })
      if (picture.width !== shot.width || picture.height !== shot.height) throw new Error('the file has changed')
      await invoke('preview_edit')
      setBase(picture)
    } catch (error) {
      setError(`The picture cannot be edited: ${String(error)}`)
    } finally {
      opening.current = false
    }
  }
  useEffect(() => () => base?.close(), [base])

  /** The edits as they are now, ready to send. */
  const rendered = async (flush = false): Promise<{ now: Op[]; body: Uint8Array; headers: Record<string, string> }> => {
    const now = current(history.current.done)
    if (!base || !now.length) return { now, body: new Uint8Array(), headers: { 'x-id': String(shot.id) } }
    const { png, width, height } = await render(base, now)
    return {
      now,
      body: png,
      headers: {
        'x-id': String(shot.id), 'x-width': String(width), 'x-height': String(height),
        'x-hidden': now.some((op) => op.tool === 'hide') ? '1' : '0', 'x-flush': flush ? '1' : '0'
      }
    }
  }
  const wasSaved = (saved: Saved, now: Op[]) => {
    history.current.saved = now
    setSavedFile(saved)
    setHideSaved(false)
    changed()
  }

  /** One thing at a time; the edits stay if it fails. */
  const run = async (failure: string, action: () => Promise<boolean>) => {
    if (busy.current) return false
    busy.current = true
    setSaving(true)
    setError('')
    try {
      return await action()
    } catch (error) {
      setError(`${failure}: ${String(error)}`)
      return false
    } finally {
      busy.current = false
      setSaving(false)
    }
  }
  const save = () => {
    sheet.current?.finish()
    const done = run('Not saved', async () => {
      if (!current(history.current.done).length) {
        setNotice('There are no edits to save. The picture is already saved.')
        return true
      }
      const { now, body, headers } = await rendered()
      wasSaved(await invoke<Saved>('save_edited', body, { headers }), now)
      return true
    })
    // Not replaced if this one was refused because another action is running.
    writing.current = Promise.all([writing.current, done])
    return done
  }
  const saveAs = () => {
    sheet.current?.finish()
    return run('Not saved', async () => {
      const { now, body, headers } = await rendered()
      const saved = await invoke<Saved | null>('save_picture_as', body, { headers })
      if (saved) wasSaved(saved, now)
      return !!saved
    })
  }
  const copy = () => {
    sheet.current?.finish()
    setCopied(false)
    return run('Not copied', async () => {
      setCopying(true)
      try {
        if (base) {
          // Unedited too, as the file may have been replaced meanwhile.
          const { png, width, height } = await render(base, current(history.current.done))
          await invoke('copy_edited', png, { headers: { 'x-id': String(shot.id), 'x-width': String(width), 'x-height': String(height) } })
        } else await invoke('copy_capture_to_clipboard', { path: shot.path })
        setCopied(true)
      } finally {
        setCopying(false)
      }
      return true
    })
  }
  const reveal = () => {
    setError('')
    invoke('reveal_capture', { path: savedFile?.path ?? shot.path }).catch((error) => setError(`Could not show the file: ${String(error)}`))
  }

  // A new capture or Quit: saved without a question, even while something else runs.
  const flush = async () => {
    try {
      sheet.current?.finish()
      flushing.current = true
      setAsking(false)
      await writing.current
      if (!unsaved()) {
        reported.current = false
        await invoke('preview_dirty', { id: shot.id, dirty: false })
        return
      }
      const { now, body, headers } = await rendered(true)
      wasSaved(await invoke<Saved>('save_edited', body, { headers }), now)
      flushing.current = false
    } catch (error) {
      flushing.current = false
      setError(`Your edits could not be saved: ${String(error)}`)
      await invoke('preview_flush_failed', { id: shot.id, reason: String(error) })
    }
  }
  command.current = (message) => {
    if (message.kind === 'flush') void flush()
    else if (message.kind === 'ask') { sheet.current?.finish(); setAsking(true) }
    else setNotice(message.text)
  }

  const onKeyDown = (event: KeyboardEvent) => {
    // The IME has its own keys.
    if (event.isComposing || event.keyCode === 229) return
    const control = event.ctrlKey && !event.altKey
    const typing = event.target instanceof HTMLTextAreaElement
    if (asking) {
      if (event.key === 'Escape' && !event.repeat) setAsking(false)
      return
    }
    if (control && !event.shiftKey && event.code === 'KeyS') {
      if (base && !event.repeat) void save()
    } else if (typing) return
    else if (base && control && event.code === 'KeyZ') step(!event.shiftKey)
    else if (base && control && !event.shiftKey && event.code === 'KeyY') step(false)
    // A held Esc, as after stopping a scrolling capture, does not close what just appeared.
    else if (event.repeat) return
    else if (event.key === 'Escape') {
      if (!base) close()
      else if (sheet.current?.cancel()) { /* The stroke in progress only. */ }
      else if (tool) { sheet.current?.finish(); setTool(null) }
      else leave()
    } else if (control && !event.shiftKey && event.code === 'KeyC') void copy()
    else return
    event.preventDefault()
  }
  const keyHandler = useRef(onKeyDown)
  keyHandler.current = onKeyDown
  useEffect(() => {
    const listener = (event: KeyboardEvent) => keyHandler.current(event)
    window.addEventListener('keydown', listener)
    return () => window.removeEventListener('keydown', listener)
  }, [])

  const crop = cropOf(ops, shot.width, shot.height)
  const status = copied ? 'Copied to the clipboard' : copying ? 'Copying…' : saving ? 'Working…'
    : unsaved() ? 'Edits not saved' : tooLarge ? `Too large to edit: ${tooLarge}` : 'Saved on this PC'

  return <div className="capture-preview">
    {base ? <>
      <Toolbar inert={asking} tool={tool} color={color} level={level}
        canUndo={history.current.done.length > 0} canRedo={history.current.undone.length > 0} canDiscard={ops.length > 0}
        onTool={(next) => { sheet.current?.finish(); setTool(next) }} onColor={setColor} onLevel={setLevel}
        onUndo={() => step(true)} onRedo={() => step(false)}
        onDiscard={() => { sheet.current?.finish(); add({ tool: 'clear' }) }}/>
      <EditorSheet ref={sheet} picture={base} ops={ops} tool={tool} color={color} level={level} onAdd={add}
        onPending={(value) => { pending.current = value; setVersion((version) => version + 1); report() }}/>
    </> : <div className="shot-frame">
      {/* One picture pixel to one screen pixel at most, so a small picture is not enlarged. */}
      <img src={convertFileSrc(shot.path)} alt="Captured screen" style={{ maxWidth: `min(100%, ${shot.width / window.devicePixelRatio}px)` }} onLoad={ready} onError={() => { setError('The picture cannot be shown.'); ready() }}/>
    </div>}
    {shot.notices.length > 0 && !base && <div className="shot-notice" role="alert"><TriangleAlert size={16}/><span>{shot.notices.join('\n')}</span></div>}
    {notice && <div className="shot-notice" role="alert"><TriangleAlert size={16}/><span>{notice}</span><button aria-label="Dismiss notice" title="Dismiss" onClick={() => setNotice('')}><X size={14}/></button></div>}
    {savedFile && !hideSaved && <div className="shot-notice done" role="status"><Check size={16}/><span>{savedFile.message}</span><button aria-label="Dismiss saved message" title="Dismiss" onClick={() => setHideSaved(true)}><X size={14}/></button></div>}
    {error && <div className="shot-notice error" role="alert"><OctagonX size={16}/><span>{error}</span></div>}
    <div className="shot-bar" inert={asking}>
      <div className="shot-info" title={tooLarge ? `Too large to edit: ${tooLarge}.` : shot.path}>
        <b>{crop.width} × {crop.height} px</b>
        <small role="status">{status}</small>
      </div>
      {base
        ? <button className="copy-button" title="Save a new file (Ctrl+S)" disabled={saving || (!ops.length && !pending.current)} onClick={() => void save()}><Save size={15}/> Save</button>
        : <button className="plain-button" title={tooLarge ? `Too large to edit: ${tooLarge}.` : 'Edit: crop, draw, add text or hide'} disabled={!!tooLarge} onClick={() => void edit()}><Pencil size={14}/> Edit</button>}
      <button className={base ? 'plain-button' : 'copy-button'} title="Ctrl+C" disabled={saving} onClick={() => void copy()}>{copied ? <Check size={15}/> : <Copy size={15}/>} {copied ? 'Copied' : 'Copy'}</button>
      <button className="plain-button" title="Choose where to save" disabled={saving} onClick={() => void saveAs()}><Download size={14}/> Save as…</button>
      <button className="plain-button" title="Show in folder" aria-label="Show in folder" onClick={reveal}><FolderOpen size={14}/><span className="wide-label">Show in folder</span></button>
      <button className="plain-button" title="Close (Esc)" aria-label="Close" onClick={leave}><X size={14}/><span className="wide-label">Close</span></button>
    </div>
    {asking && <div className="ask" role="alertdialog" aria-modal="true" aria-labelledby="ask-title">
      <div>
        <h2 id="ask-title">Save your edits?</h2>
        <p>They are not saved yet. The picture as it was captured stays on this PC either way{ops.some((op) => op.tool === 'hide') ? ', with what you hid in it' : ''}.</p>
        <div>
          <button className="copy-button" autoFocus disabled={saving} onClick={async () => {
            setAsking(false)
            // With something hidden, the window stays to say where the original is.
            const hidden = current(history.current.done).some((op) => op.tool === 'hide')
            if (await save() && !hidden) close()
          }}>Save</button>
          <button className="plain-button" onClick={close}>Discard</button>
          <button className="plain-button" onClick={() => setAsking(false)}>Cancel</button>
        </div>
      </div>
    </div>}
  </div>
}

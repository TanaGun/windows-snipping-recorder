import { useEffect, useRef, useState } from 'react'
import { Channel, convertFileSrc, invoke } from '@tauri-apps/api/core'
import { Check, Copy, Download, FolderOpen, OctagonX, Pencil, Save, TriangleAlert, X } from 'lucide-react'
import { EditorSheet, type SheetHandle } from './editor/EditorSheet'
import * as steps from './editor/history'
import { cropOf, colors, highlightWidths, textSizes, widths, type Op, type Shape, type Tool } from './editor/paint'
import { render } from './editor/render'
import { drawableFonts } from './editor/fonts'
import { Toolbar, type FontFamily } from './editor/Toolbar'
import './editor/editor.css'

type Shot = { id: number; path: string; width: number; height: number; notices: string[]; copied: boolean; edit: boolean }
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
const fontKey = 'sniprecord.textFont'
const nudges: Record<string, [number, number]> = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }

/** Which of thin, medium and thick a shape has; a cover has none. */
const levelOf = (shape: Shape) => shape.tool === 'hide' ? -1
  : shape.tool === 'text' ? textSizes.indexOf(shape.size)
  : (shape.tool === 'highlight' ? highlightWidths : widths).indexOf(shape.width)
const atLevel = (shape: Shape, level: number): Shape => shape.tool === 'hide' ? shape
  : shape.tool === 'text' ? { ...shape, size: textSizes[level] }
  : { ...shape, width: (shape.tool === 'highlight' ? highlightWidths : widths)[level] }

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
    // Ctrl and the wheel, and Ctrl+0, are for the picture, never for the page.
    const wheel = (event: WheelEvent) => { if (event.ctrlKey) event.preventDefault() }
    const zoomKeys = (event: KeyboardEvent) => { if (event.ctrlKey && ['Digit0', 'Numpad0', 'Equal', 'Minus'].includes(event.code)) event.preventDefault() }
    window.addEventListener('contextmenu', block)
    window.addEventListener('keydown', keys)
    window.addEventListener('keydown', zoomKeys)
    window.addEventListener('wheel', wheel, { passive: false })
    return () => {
      window.removeEventListener('contextmenu', block)
      window.removeEventListener('keydown', keys)
      window.removeEventListener('keydown', zoomKeys)
      window.removeEventListener('wheel', wheel)
    }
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
  const history = useRef(steps.start)
  const savedOps = useRef<Op[]>([])
  const pending = useRef(false)
  const [, setVersion] = useState(0)
  const [tool, setTool] = useState<Tool | null>('pen')
  const [color, setColor] = useState<string>(colors[0][1])
  const [level, setLevel] = useState(1)
  const [selectedId, setSelectedId] = useState<number | null>(null)
  const [zoom, setZoom] = useState({ ratio: 1, fit: true })
  const [families, setFamilies] = useState<FontFamily[]>([])
  // The font chosen last. One that is gone counts as the default.
  const [chosenFont, setChosenFont] = useState(() => localStorage.getItem(fontKey) ?? '')
  const family = families.some(({ name }) => name === chosenFont) ? chosenFont : ''
  const sheet = useRef<SheetHandle>(null)

  const ops = history.current.now
  const shapeOf = (list: Op[]) => list.find((op): op is Shape => op.id === selectedId && op.tool !== 'crop')
  const selected = tool === 'select' ? shapeOf(ops) : undefined
  const tooLarge = shot.width * shot.height > maxPixels ? 'over 50 million pixels'
    : shot.width > maxSide || shot.height > maxSide ? `a side over ${maxSide} pixels` : ''
  const unsaved = () => pending.current || steps.unsaved(history.current.now, savedOps.current)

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
  const apply = (now: Op[], merge = false) => {
    history.current = steps.change(history.current, now, merge)
    changed()
  }
  const add = (op: Op) => apply([...history.current.now, op])
  const replace = (shape: Shape, merge = false) => apply(history.current.now.map((op) => op.id === shape.id ? shape : op), merge)
  const remove = (id: number) => apply(history.current.now.filter((op) => op.id !== id))
  const step = (back: boolean) => {
    sheet.current?.finish()
    const next = (back ? steps.undo : steps.redo)(history.current)
    if (next === history.current) return
    history.current = next
    changed()
  }
  /** A colour, size or font for what is selected: one step, if it changes anything. */
  const restyle = (change: (shape: Shape) => Shape) => {
    const shape = tool === 'select' ? shapeOf(history.current.now) : undefined
    if (!shape) return
    const next = change(shape)
    if (JSON.stringify(next) !== JSON.stringify(shape)) replace(next)
  }
  const chooseFont = (name: string) => {
    setChosenFont(name)
    localStorage.setItem(fontKey, name)
    restyle((shape) => shape.tool === 'text' ? { ...shape, family: name } : shape)
  }

  // The window appears once the picture is there, or cannot be.
  const ready = () => invoke('preview_ready', { id: shot.id })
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
      // Without the list there is still the default font.
      setFamilies(drawableFonts(await invoke<FontFamily[]>('list_fonts').catch(() => [])))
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
    const now = history.current.now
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
    savedOps.current = now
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
      if (!history.current.now.length) {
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
          const { png, width, height } = await render(base, history.current.now)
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
    const bare = !event.ctrlKey && !event.altKey && !event.metaKey
    // In the text box and the font list the other keys are theirs.
    const typing = event.target instanceof HTMLTextAreaElement || event.target instanceof HTMLSelectElement
    if (asking) {
      if (event.key === 'Escape' && !event.repeat) setAsking(false)
      return
    }
    if (control && !event.shiftKey && event.code === 'KeyS') {
      if (base && !event.repeat) void save()
    } else if (base && control && (event.code === 'Digit0' || event.code === 'Numpad0')) sheet.current?.zoom('fit')
    else if (typing) return
    else if (base && control && event.code === 'KeyZ') step(!event.shiftKey)
    else if (base && control && !event.shiftKey && event.code === 'KeyY') step(false)
    else if (selected && bare && event.key in nudges) {
      const [x, y] = nudges[event.key], far = event.shiftKey ? 10 : 1
      sheet.current?.nudge(x * far, y * far, event.repeat)
    }
    // A held Esc, as after stopping a scrolling capture, does not close what just appeared.
    else if (event.repeat) return
    else if (selected && bare && event.key === 'Delete') {
      sheet.current?.finish()
      remove(selected.id)
      setSelectedId(null)
    }
    // Enter on a button presses the button.
    else if (selected?.tool === 'text' && bare && event.key === 'Enter' && !(event.target instanceof HTMLButtonElement)) sheet.current?.retype()
    else if (event.key === 'Escape') {
      if (!base) close()
      else if (sheet.current?.cancel()) { /* The stroke or move in progress only. */ }
      else if (selected) setSelectedId(null)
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
      <Toolbar inert={asking} tool={tool}
        color={selected?.color ?? color} level={selected ? levelOf(selected) : level}
        family={selected?.tool === 'text' ? selected.family : family} families={families}
        showFonts={tool === 'text' || selected?.tool === 'text'} zoom={zoom}
        canUndo={history.current.past.length > 0} canRedo={history.current.next.length > 0} canDiscard={ops.length > 0}
        onTool={(next) => { sheet.current?.finish(); setTool(next); setSelectedId(null) }}
        onColor={(next) => { setColor(next); restyle((shape) => ({ ...shape, color: next })) }}
        onLevel={(next) => { setLevel(next); restyle((shape) => atLevel(shape, next)) }}
        onFamily={chooseFont} onZoom={(to) => sheet.current?.zoom(to)}
        onUndo={() => step(true)} onRedo={() => step(false)}
        onDiscard={() => { sheet.current?.finish(); setSelectedId(null); apply([]) }}/>
      <EditorSheet ref={sheet} picture={base} ops={ops} tool={tool} color={color} level={level} family={family} selected={selected}
        onAdd={add} onReplace={replace} onRemove={remove} onSelect={setSelectedId}
        onZoom={(ratio, fit) => setZoom((now) => now.ratio === ratio && now.fit === fit ? now : { ratio, fit })}
        onPending={(value) => { pending.current = value; setVersion((version) => version + 1); report() }}/>
    </> : <div className="shot-frame">
      {/* One picture pixel to one screen pixel at most, so a small picture is not enlarged. */}
      <img src={convertFileSrc(shot.path)} alt="Captured screen" style={{ maxWidth: `min(100%, ${shot.width / window.devicePixelRatio}px)` }} onLoad={async () => { await ready(); if (shot.edit) void edit() }} onError={() => { setError('The picture cannot be shown.'); void ready() }}/>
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
            const hidden = history.current.now.some((op) => op.tool === 'hide')
            if (await save() && !hidden) close()
          }}>Save</button>
          <button className="plain-button" onClick={close}>Discard</button>
          <button className="plain-button" onClick={() => setAsking(false)}>Cancel</button>
        </div>
      </div>
    </div>}
  </div>
}

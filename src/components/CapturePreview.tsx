import { useEffect, useRef, useState } from 'react'
import { Channel, convertFileSrc, invoke } from '@tauri-apps/api/core'
import { Check, Copy, FolderOpen, OctagonX, TriangleAlert, X } from 'lucide-react'

type Shot = { id: number; path: string; width: number; height: number; notices: string[]; copied: boolean }

const close = () => void invoke('close_preview')

export function CapturePreview() {
  // Null while hidden, so that the picture's memory is released.
  const [shot, setShot] = useState<Shot | null>(null)

  useEffect(() => {
    const channel = new Channel<Shot | null>()
    channel.onmessage = setShot
    void invoke('preview_listen', { channel })
  }, [])

  // A new picture starts without the messages of the one before.
  return shot && <Picture key={shot.id} shot={shot}/>
}

function Picture({ shot }: { shot: Shot }) {
  const [copied, setCopied] = useState(shot.copied)
  const [copying, setCopying] = useState(false)
  const [error, setError] = useState('')
  const busy = useRef(false)

  // The window appears once the picture is there, or cannot be.
  const ready = () => void invoke('preview_ready', { id: shot.id })

  const copy = async () => {
    if (busy.current) return
    busy.current = true
    setCopying(true)
    setCopied(false)
    setError('')
    try {
      await invoke('copy_capture_to_clipboard', { path: shot.path })
      setCopied(true)
    } catch (error) {
      setError(`Not copied: ${String(error)}`)
    } finally {
      busy.current = false
      setCopying(false)
    }
  }
  const reveal = () => {
    setError('')
    invoke('reveal_capture', { path: shot.path }).catch((error) => setError(`Could not show the file: ${String(error)}`))
  }

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      // A held Esc, as after stopping a scrolling capture, does not close what just appeared.
      if (event.repeat) return
      if (event.key === 'Escape') close()
      else if (event.ctrlKey && !event.altKey && !event.shiftKey && event.code === 'KeyC') void copy()
      else return
      event.preventDefault()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [])

  return <div className="capture-preview">
    <div className="shot-frame">
      {/* One picture pixel to one screen pixel at most, so a small picture is not enlarged. */}
      <img src={convertFileSrc(shot.path)} alt="Captured screen" style={{ maxWidth: `min(100%, ${shot.width / window.devicePixelRatio}px)` }} onLoad={ready} onError={() => { setError('The picture cannot be shown.'); ready() }}/>
    </div>
    {shot.notices.length > 0 && <div className="shot-notice" role="alert"><TriangleAlert size={16}/><span>{shot.notices.join('\n')}</span></div>}
    {error && <div className="shot-notice error" role="alert"><OctagonX size={16}/><span>{error}</span></div>}
    <div className="shot-bar">
      <div className="shot-info" title={shot.path}>
        <b>{shot.width} × {shot.height} px</b>
        <small role="status">{copied ? 'Copied to the clipboard' : copying ? 'Copying…' : 'Saved on this PC'}</small>
      </div>
      <button className="copy-button" title="Ctrl+C" disabled={copying} onClick={copy}>{copied ? <Check size={15}/> : <Copy size={15}/>} {copied ? 'Copied' : 'Copy'}</button>
      <button className="plain-button" onClick={reveal}><FolderOpen size={14}/> Show in folder</button>
      <button className="plain-button" title="Esc" onClick={close}><X size={14}/> Close</button>
    </div>
  </div>
}

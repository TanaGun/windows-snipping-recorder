import { useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import {
  AppWindow, Check, ChevronDown, CircleDot, Copy, Image, Mic, Monitor, MoveVertical, OctagonX, Scissors, ShieldCheck,
  StopCircle, Timer, TriangleAlert, Video, X
} from 'lucide-react'
import { RegionOverlay } from './components/RegionOverlay'
import { formatDuration } from './formatDuration'
import './styles/app.css'

type CaptureSource = 'Region' | 'Window' | 'Full screen' | 'Scrolling'
type NativeCapture = { path: string; width: number; height: number }
type ScrollCapture = NativeCapture & { notices: string[] }
type CaptureWindow = { handle: number; title: string; width: number; height: number }
type NativeRecording = { path: string; warnings: string[] }
type RecordingPhase = 'idle' | 'starting' | 'recording' | 'saving'

// Only system audio is remembered: the microphone is always off when the app starts.
const systemAudioKey = 'sniprecord.systemAudio'
const recordingTitles: Record<RecordingPhase, string> = {
  idle: 'Record your screen', starting: 'Starting…', recording: 'Recording', saving: 'Saving…'
}

const isTauri = () => '__TAURI_INTERNALS__' in window

const sources: { label: CaptureSource; icon: typeof Scissors; hint: string }[] = [
  { label: 'Region', icon: Scissors, hint: 'Drag anywhere on display 1' },
  { label: 'Window', icon: AppWindow, hint: 'Choose an app window' },
  { label: 'Full screen', icon: Monitor, hint: 'Capture display 1' },
  { label: 'Scrolling', icon: MoveVertical, hint: 'Long pages as one image' },
]

const delays = [0, 3, 5, 10]
const delayLabel = (seconds: number) => seconds ? `${seconds} seconds` : 'No delay'

function App() {
  const [source, setSource] = useState<CaptureSource>('Region')
  const [delaySecs, setDelaySecs] = useState(0)
  const [showDelays, setShowDelays] = useState(false)

  const [phase, setPhase] = useState<RecordingPhase>('idle')
  const [systemAudio, setSystemAudio] = useState(() => localStorage.getItem(systemAudioKey) !== 'false')
  const [microphone, setMicrophone] = useState(false)
  const [warnings, setWarnings] = useState<string[]>([])
  const recording = phase === 'recording'
  const [seconds, setSeconds] = useState(0)
  const [toast, setToast] = useState('')
  const [error, setError] = useState('')
  const [capturing, setCapturing] = useState(false)
  const [capture, setCapture] = useState<NativeCapture | null>(null)
  const [windows, setWindows] = useState<CaptureWindow[]>([])
  const [showWindowPicker, setShowWindowPicker] = useState(false)
  const [captureNotices, setCaptureNotices] = useState<string[]>([])

  useEffect(() => { localStorage.setItem(systemAudioKey, String(systemAudio)) }, [systemAudio])
  useEffect(() => {
    if (!recording) return
    // Measured from the clock: timers slow down while the window is hidden for a capture.
    const startedAt = Date.now()
    const id = window.setInterval(() => setSeconds(Math.floor((Date.now() - startedAt) / 1000)), 500)
    return () => window.clearInterval(id)
  }, [recording])
  useEffect(() => {
    if (!toast) return
    const id = window.setTimeout(() => setToast(''), 2800)
    return () => window.clearTimeout(id)
  }, [toast])

  // Commands no longer block the UI, so a double click must not send a second request.
  const recordingPending = useRef(false)
  const toggleRecording = async () => {
    if (!isTauri()) { setError('Recording requires the Windows desktop build'); return }
    if (recordingPending.current) return
    recordingPending.current = true
    try {
      if (recording) {
        setPhase('saving')
        const result = await invoke<NativeRecording>('stop_screen_recording')
        setPhase('idle')
        setWarnings(result.warnings)
        setToast(`Saved MP4 locally: ${result.path}`)
      } else {
        setPhase('starting')
        setWarnings([])
        setError((previous) => previous.startsWith('Recording') ? '' : previous)
        await invoke<NativeRecording>('start_screen_recording', { systemAudio, microphone })
        setSeconds(0)
        setPhase('recording')
        const sources = systemAudio && microphone ? 'screen, system audio and microphone'
          : systemAudio ? 'screen and system audio'
          : microphone ? 'screen and microphone' : 'screen, without sound,'
        setToast(`Recording ${sources} locally`)
      }
    } catch (error) {
      setPhase('idle')
      setError(`Recording failed: ${String(error)}`)
    } finally {
      recordingPending.current = false
    }
  }

  // The recording can end without a click, when FFmpeg dies. Stopping then returns the reason.
  const stopRef = useRef(toggleRecording)
  stopRef.current = toggleRecording
  useEffect(() => {
    if (!recording) return
    let current = true
    const id = window.setInterval(async () => {
      const running = await invoke<boolean>('recording_running')
      if (current && !running) void stopRef.current()
    }, 500)
    return () => { current = false; window.clearInterval(id) }
  }, [recording])

  // State updates arrive after a re-render, too late to stop a double submit.
  const capturePending = useRef(false)
  const runCapture = async (failure: string, action: () => Promise<void>) => {
    if (capturePending.current) return
    capturePending.current = true
    setCapturing(true)
    try {
      await action()
    } catch (error) {
      setError(`${failure}: ${String(error)}`)
    } finally {
      capturePending.current = false
      setCapturing(false)
    }
  }
  const showCapture = (result: NativeCapture, notices: string[] = []) => {
    setCapture(result)
    setCaptureNotices(notices)
    setToast(`Saved ${result.width} × ${result.height} PNG locally`)
  }
  const takeCapture = () => {
    if (!isTauri()) { setError(`${source} capture requires the Windows desktop build`); return }
    if (source === 'Window') {
      return runCapture('Could not list windows', async () => {
        const available = await invoke<CaptureWindow[]>('list_capture_windows')
        if (!available.length) { setError('No capturable windows are available.'); return }
        setWindows(available)
        setShowWindowPicker(true)
      })
    }
    return runCapture('Capture failed', async () => {
      if (source === 'Region') {
        const result = await invoke<NativeCapture | null>('capture_region', { delaySecs })
        if (result) showCapture(result)
        else setToast('Region capture cancelled')
      } else if (source === 'Scrolling') {
        const result = await invoke<ScrollCapture | null>('capture_scrolling', { delaySecs })
        if (result) showCapture(result, result.notices)
        else setToast('Scrolling capture cancelled')
      } else {
        showCapture(await invoke<NativeCapture>('capture_screen', { delaySecs }))
      }
    })
  }
  const captureSelectedWindow = (target: CaptureWindow) => {
    setShowWindowPicker(false)
    return runCapture('Window capture failed', async () => {
      showCapture(await invoke<NativeCapture>('capture_window', { handle: target.handle, delaySecs }))
    })
  }
  const copyCapture = async () => {
    if (!capture) return
    try {
      await invoke('copy_capture_to_clipboard', { path: capture.path })
      setToast('Copied image to clipboard')
    } catch (error) {
      setError(`Clipboard copy failed: ${String(error)}`)
    }
  }

  return <main className="app-shell">
    <header>
      <div className="brand"><span className="brand-mark"><Scissors size={21}/></span><span>Snip<span>Record</span></span></div>
      <div className="privacy-card"><ShieldCheck size={18}/><div><b>Local only</b><small>Nothing leaves this PC</small></div></div>
    </header>

    <section className="capture-panel">
      <div className="section-heading">
        <h1>Capture your screen</h1>
        <button className="delay-button" aria-expanded={showDelays} onClick={() => setShowDelays(!showDelays)}><Timer size={16}/>{delayLabel(delaySecs)}<ChevronDown size={14}/></button>
        {showDelays && <div className="delay-menu">{delays.map((value) => <button key={value} onClick={() => { setDelaySecs(value); setShowDelays(false) }}>{delayLabel(value)}{value === delaySecs && <Check size={14}/>}</button>)}</div>}
      </div>
      <p className="capture-help">Choose what you want to capture. Captures are saved on this PC automatically.</p>
      <div className="source-grid">{sources.map(({ label, icon: Icon, hint }) => <button key={label} className={`source-card ${source === label ? 'selected' : ''}`} aria-pressed={source === label} onClick={() => setSource(label)}><span className="source-icon"><Icon size={23}/></span><b>{label}</b><small>{hint}</small>{source === label && <span className="selected-dot"><Check size={12}/></span>}</button>)}</div>
      <button className="start-capture" disabled={capturing} onClick={takeCapture}><Scissors size={18}/> {capturing ? 'Capturing…' : 'Start capture'}</button>
    </section>

    <section className="record-card">
      <div>
        <div className="record-head">
          <h2>{recordingTitles[phase]}</h2>
          <span className={recording ? 'recording-badge live' : 'recording-badge'}><CircleDot size={13}/>{recording || phase === 'saving' ? formatDuration(seconds) : phase === 'starting' ? 'Wait' : 'Ready'}</span>
          {microphone && (recording || phase === 'starting') && <span className="recording-badge live"><Mic size={13}/>Mic on</span>}
        </div>
        <p>Whole desktop (all monitors), MP4 at up to 30 FPS. Needs FFmpeg.</p>
      </div>
      <div className="audio-toggles">
        {([['System audio', systemAudio, setSystemAudio], ['Microphone', microphone, setMicrophone]] as const).map(([label, on, set]) => <button key={label} type="button" role="switch" aria-checked={on} className="toggle" disabled={phase !== 'idle'} onClick={() => set(!on)}><span className="toggle-track" aria-hidden="true"/>{label}</button>)}
      </div>
      <button className={`record-button ${recording ? 'stop' : ''}`} disabled={phase === 'starting' || phase === 'saving'} onClick={toggleRecording}>{recording ? <StopCircle size={18}/> : <Video size={18}/>} {phase === 'starting' ? 'Starting…' : phase === 'saving' ? 'Saving…' : recording ? 'Stop recording' : 'Start recording'}</button>
    </section>

    <div className="preview-column">
      <section className="preview-panel">
        <div className="preview-bar">
          <div><h2>Preview</h2>{capture && <span className="file-pill"><Image size={14}/> PNG • {capture.width} × {capture.height}</span>}</div>
          <button className="copy-button" disabled={!capture} onClick={copyCapture}><Copy size={16}/> Copy</button>
        </div>
        <div className="preview-body">
          {capture
            ? <><div className={`preview-frame ${capture.height > capture.width * 1.5 ? 'tall' : ''}`} key={capture.path}><img className="native-preview" src={convertFileSrc(capture.path)} alt="Captured screen"/></div><p className="saved-path" title={capture.path}>Saved to {capture.path}</p></>
            : <div className="preview-empty"><Image size={28}/><p>No capture yet</p></div>}
        </div>
      </section>

      {/* In the layout flow, so a notice shrinks the preview instead of covering a control. */}
      <div className="notices">
        {error && <div className="toast error" role="alert"><OctagonX size={17}/><span>{error}</span><button aria-label="Dismiss error" onClick={() => setError('')}><X size={15}/></button></div>}
        {warnings.length > 0 && <div className="toast warning" role="alert"><TriangleAlert size={17}/><span>{warnings.join('\n')}</span><button aria-label="Dismiss warning" onClick={() => setWarnings([])}><X size={15}/></button></div>}
        {captureNotices.length > 0 && <div className="toast warning" role="alert"><TriangleAlert size={17}/><span>{captureNotices.join('\n')}</span><button aria-label="Dismiss capture notice" onClick={() => setCaptureNotices([])}><X size={15}/></button></div>}
        {toast && <div className="toast" role="status"><Check size={17}/><span title={toast}>{toast}</span></div>}
      </div>
    </div>
    {showWindowPicker && <div className="window-picker-overlay" role="dialog" aria-modal="true" aria-label="Choose a window to capture">
      <section className="window-picker">
        <div className="window-picker-head"><div><p className="eyebrow">WINDOW CAPTURE</p><h2>Choose a window</h2><p>Only visible, non-minimized windows are listed.</p></div><button aria-label="Close" onClick={() => setShowWindowPicker(false)}>×</button></div>
        <div className="window-list">{windows.map((target) => <button key={target.handle} onClick={() => captureSelectedWindow(target)}><AppWindow size={18}/><span><b>{target.title}</b><small>{target.width} × {target.height}</small></span></button>)}</div>
        <button className="window-picker-cancel" onClick={() => setShowWindowPicker(false)}>Cancel</button>
      </section>
    </div>}
  </main>
}

const isRegionView = window.__SNIP_VIEW__ === 'region'
if (isRegionView) document.body.classList.add('region-view')
createRoot(document.getElementById('root')!).render(isRegionView ? <RegionOverlay /> : <App />)

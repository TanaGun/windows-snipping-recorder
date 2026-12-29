import { useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { Channel, convertFileSrc, invoke } from '@tauri-apps/api/core'
import {
  AppWindow, Check, ChevronDown, CircleDot, Copy, History, Image, Mic, Monitor, MoveVertical, OctagonX, Scissors, ShieldCheck,
  Settings as Gear, StopCircle, Timer, TriangleAlert, Video, X
} from 'lucide-react'
import { CaptureMenu } from './components/CaptureMenu'
import { CapturePreview } from './components/CapturePreview'
import { HistoryPage } from './components/HistoryPage'
import { RegionOverlay } from './components/RegionOverlay'
import { printScreenSetting, SettingsPage, type Folder, type Settings, type ShortcutAction } from './components/SettingsPage'
import { formatDuration } from './formatDuration'
import mark from '../src-tauri/icons/icon.svg'
import './styles/theme.css'
import './styles/app.css'

type CaptureSource = 'Region' | 'Window' | 'Full screen' | 'Scrolling'
type NativeCapture = { path: string; width: number; height: number; notice?: string; copied: boolean }
type ScrollCapture = NativeCapture & { notices: string[] }
type CaptureWindow = { handle: number; title: string; width: number; height: number }
type NativeRecording = { path: string; warnings: string[] }
type RecordingPhase = 'idle' | 'starting' | 'recording' | 'saving'
type RecordingStatus = { running: boolean; paused: boolean; seconds: number }
/** Asked by a shortcut, the capture menu or the tray. */
type ShortcutPressed = { action: ShortcutAction | 'settings' | 'history'; handle: number }

// Only system audio is remembered: the microphone is always off when the app starts.
const systemAudioKey = 'sniprecord.systemAudio'
const recordingTitles: Record<RecordingPhase, string> = {
  idle: 'Record your screen', starting: 'Starting…', recording: 'Recording', saving: 'Saving…'
}

const isTauri = () => '__TAURI_INTERNALS__' in window

/** A Windows notification, unless the window is in front and shows it itself. */
const announce = (message: string, failure = false, hiddenOnly = false) =>
  void invoke('announce', { message, failure, brief: !failure, hiddenOnly })

const sources: { label: CaptureSource; icon: typeof Scissors; hint: string }[] = [
  { label: 'Region', icon: Scissors, hint: 'Drag anywhere on display 1' },
  { label: 'Window', icon: AppWindow, hint: 'Choose an app window' },
  { label: 'Full screen', icon: Monitor, hint: 'Capture display 1' },
  { label: 'Scrolling', icon: MoveVertical, hint: 'Long pages as one image' },
]

const sourceActions: Record<CaptureSource, ShortcutAction> = {
  'Region': 'region', 'Window': 'window', 'Full screen': 'fullScreen', 'Scrolling': 'scrolling'
}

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
  const [paused, setPaused] = useState(false)
  const [printScreenNotice, setPrintScreenNotice] = useState(false)
  const [toast, setToast] = useState('')
  const [error, setError] = useState('')
  const [capturing, setCapturing] = useState(false)
  const [capture, setCapture] = useState<NativeCapture | null>(null)
  const [windows, setWindows] = useState<CaptureWindow[]>([])
  const [showWindowPicker, setShowWindowPicker] = useState(false)
  const [captureNotices, setCaptureNotices] = useState<string[]>([])
  const [showSettings, setShowSettings] = useState(false)
  const [showHistory, setShowHistory] = useState(false)
  const [settingsFocus, setSettingsFocus] = useState<Folder | null>(null)
  const [recorded, setRecorded] = useState('')
  const [settings, setSettings] = useState<Settings | null>(null)
  const [dismissedNotice, setDismissedNotice] = useState('')
  const folderDialogOpen = useRef(false)

  useEffect(() => { localStorage.setItem(systemAudioKey, String(systemAudio)) }, [systemAudio])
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
        setRecorded(result.path)
        setToast(`Saved MP4 locally: ${result.path}`)
        announce(['Recording saved.', ...result.warnings].join(' '), result.warnings.length > 0)
      } else {
        setPhase('starting')
        setWarnings([])
        setError((previous) => previous.startsWith('Recording') ? '' : previous)
        const started = await invoke<NativeRecording>('start_screen_recording', { systemAudio, microphone })
        setWarnings(started.warnings)
        // Without a window on the screen there would be no sign but the tray icon. The notification
        // is in the first seconds of the video.
        if (started.warnings.length) announce(started.warnings.join(' '), true)
        else announce(`Recording started. Microphone ${microphone ? 'ON' : 'off'}.`, false, true)
        setSeconds(0)
        setPaused(false)
        setPhase('recording')
        const sources = systemAudio && microphone ? 'screen, system audio and microphone'
          : systemAudio ? 'screen and system audio'
          : microphone ? 'screen and microphone' : 'screen, without sound,'
        setToast(`Recording ${sources} locally`)
      }
    } catch (error) {
      setPhase('idle')
      setError(`Recording failed: ${String(error)}`)
      announce(`Recording failed: ${String(error)}`, true)
    } finally {
      recordingPending.current = false
    }
  }

  // The taskbar shows it while the window is minimised.
  useEffect(() => {
    if (isTauri()) void invoke('show_recording_state', { recording, paused })
  }, [recording, paused])

  // The recording can end without a click, when FFmpeg dies. Stopping then returns the reason.
  const stopRef = useRef(toggleRecording)
  stopRef.current = toggleRecording
  useEffect(() => {
    if (!recording) return
    let current = true
    // The time is counted by the app, which knows about pauses.
    const id = window.setInterval(async () => {
      const status = await invoke<RecordingStatus>('recording_status')
      if (!current) return
      if (!status.running) { void stopRef.current(); return }
      setSeconds(status.seconds)
      setPaused(status.paused)
    }, 500)
    return () => { current = false; window.clearInterval(id); setPaused(false) }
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
      announce(`${failure}: ${String(error)}`, true)
    } finally {
      capturePending.current = false
      setCapturing(false)
    }
  }
  const showCapture = async (result: NativeCapture, notices: string[] = []) => {
    setCapture(result)
    const all = result.notice ? [result.notice, ...notices] : [...notices]
    setCaptureNotices([...all])
    setShowSettings(false)
    setShowHistory(false)
    const saved = `Saved ${result.width} × ${result.height} PNG locally${result.copied ? ' and copied it' : ''}`
    setToast(saved)
    // Edits of the picture before are saved first, and the new preview says so.
    const edits = await invoke<string | null>('settle_edits').catch(() => null)
    if (edits) {
      all.push(edits)
      setCaptureNotices([...all])
    }
    // The preview window says it itself. Without it, a notification does.
    const previewed = await invoke<boolean>('show_preview', { path: result.path, notices: all, copied: result.copied })
      .catch(() => false)
    if (!previewed) announce([`${saved}.`, ...all].join(' '), all.length > 0)
  }
  const takeCapture = (source: CaptureSource) => {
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
        if (result) await showCapture(result)
        else setToast('Region capture cancelled')
      } else if (source === 'Scrolling') {
        const result = await invoke<ScrollCapture | null>('capture_scrolling', { delaySecs })
        if (result) await showCapture(result, result.notices)
        else setToast('Scrolling capture cancelled')
      } else {
        await showCapture(await invoke<NativeCapture>('capture_screen', { delaySecs }))
      }
    })
  }
  const captureSelectedWindow = (target: CaptureWindow) => {
    setShowWindowPicker(false)
    return runCapture('Window capture failed', async () => {
      await showCapture(await invoke<NativeCapture>('capture_window', { handle: target.handle, delaySecs }))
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

  // Read again each time, because Windows may have changed what starts with it.
  const openSettings = (open: boolean, folder: Folder | null = null) => {
    setShowDelays(false)
    setSettingsFocus(folder)
    setShowSettings(open)
    if (open) setShowHistory(false)
    if (open && isTauri()) void invoke<Settings>('get_settings').then(setSettings)
  }

  const openHistory = (open: boolean) => {
    setShowDelays(false)
    setShowHistory(open)
    if (open) setShowSettings(false)
  }

  // A shortcut, the capture menu and the tray do what the buttons do. The guards are the same
  // references the buttons use.
  const onShortcut = ({ action, handle }: ShortcutPressed) => {
    if (action === 'settings') { setShowWindowPicker(false); openSettings(true); return }
    if (action === 'history') {
      // The folder dialog belongs to the settings page, which stays for it.
      if (!folderDialogOpen.current) { setShowWindowPicker(false); openHistory(true) }
      return
    }
    if (capturePending.current || recordingPending.current) return
    // The folder dialog blocks the buttons; only stopping or starting a recording stays possible.
    if (folderDialogOpen.current && action !== 'recording') return
    setShowWindowPicker(false)
    setShowDelays(false)
    if (action === 'recording') return toggleRecording()
    if (action === 'menu') return
    const chosen = sources.find(({ label }) => sourceActions[label] === action)!.label
    setSource(chosen)
    if (action !== 'window') return takeCapture(chosen)
    // The window in front, without the picker.
    return runCapture('Window capture failed', async () => {
      await showCapture(await invoke<NativeCapture>('capture_front_window', { handle, delaySecs }))
    })
  }
  const shortcutRef = useRef(onShortcut)
  shortcutRef.current = onShortcut
  useEffect(() => {
    if (!isTauri()) return
    const channel = new Channel<ShortcutPressed>()
    channel.onmessage = (pressed) => { void shortcutRef.current(pressed) }
    void invoke('listen_shortcuts', { channel })
    // Registers again, in case the page was reloaded while new keys were being pressed.
    invoke<Settings>('resume_shortcuts').then(setSettings)
      .catch((error) => setError(`Settings are unavailable: ${String(error)}`))
  }, [])
  // Said once; the settings page keeps saying it.
  useEffect(() => {
    if (!settings?.snippingTool || settings.options.printScreenHintShown) return
    setPrintScreenNotice(true)
    void invoke<boolean>('window_minimised').then((hidden) => {
      if (!hidden) void invoke<Settings>('set_option', { option: 'printScreenHintShown', value: true }).then(setSettings).catch(() => {})
    })
  }, [settings?.snippingTool])
  const refused = settings?.shortcuts.filter((shortcut) => shortcut.refused) ?? []
  const settingsNotice = [
    settings?.notice,
    refused.length && `Windows refused these shortcuts, because another program or Windows itself is using them: ${refused.map((shortcut) => `${shortcut.name} (${shortcut.label})`).join(', ')}. Choose others in Settings.`,
  ].filter(Boolean).join('\n')
  // Only an error of the settings page is cleared by a later success there.
  const settingsError = (message: string) => setError((previous) =>
    message || (/^(Shortcut not|Folder not|Setting not|Could not open the folder)/.test(previous) ? '' : previous))
  const tooltip = (action: ShortcutAction) => {
    const shortcut = settings?.shortcuts.find((item) => item.action === action)
    if (!shortcut?.label || shortcut.refused) return undefined
    return action === 'window' ? `${shortcut.label} captures the window in front` : `Shortcut: ${shortcut.label}`
  }

  // Where a file went leads to where that is chosen.
  const savedLine = (path: string, folder: Folder) => <div className="saved-line">
    <p className="saved-path" title={path}>Saved to {path}</p>
    <button className="plain-button" aria-label={`Change folder for ${folder === 'pictures' ? 'pictures' : 'videos'}`} title="Open this folder setting" disabled={!settings} onClick={() => openSettings(true, folder)}>Change folder</button>
  </div>

  // In the layout flow, so a notice shrinks what is above it instead of covering a control.
  const notices = <div className="notices">
    {error && <div className="toast error" role="alert"><OctagonX size={17}/><span>{error}</span><button aria-label="Dismiss error" onClick={() => setError('')}><X size={15}/></button></div>}
    {warnings.length > 0 && <div className="toast warning" role="alert"><TriangleAlert size={17}/><span>{warnings.join('\n')}</span><button aria-label="Dismiss warning" onClick={() => setWarnings([])}><X size={15}/></button></div>}
    {captureNotices.length > 0 && <div className="toast warning" role="alert"><TriangleAlert size={17}/><span>{captureNotices.join('\n')}</span><button aria-label="Dismiss capture notice" onClick={() => setCaptureNotices([])}><X size={15}/></button></div>}
    {settingsNotice && settingsNotice !== dismissedNotice && <div className="toast warning" role="alert"><TriangleAlert size={17}/><span>{settingsNotice}</span><button aria-label="Dismiss settings notice" onClick={() => setDismissedNotice(settingsNotice)}><X size={15}/></button></div>}
    {printScreenNotice && settings?.snippingTool && <div className="toast warning" role="alert"><TriangleAlert size={17}/><span>Print Screen is set for SnipRecord, but Snipping Tool may open instead. To prevent that, {printScreenSetting}.</span><button aria-label="Dismiss Print Screen notice" onClick={() => { setPrintScreenNotice(false); void invoke<Settings>('set_option', { option: 'printScreenHintShown', value: true }).then(setSettings).catch(() => {}) }}><X size={15}/></button></div>}
    {toast && <div className="toast" role="status"><Check size={17}/><span title={toast}>{toast}</span></div>}
  </div>

  return <main className="app-shell">
    <header>
      <div className="brand"><img className="brand-mark" src={mark} alt=""/><span>Snip<span>Record</span></span></div>
      <div className="header-end">
        <div className="privacy-card"><ShieldCheck size={18}/><div><b>Local only</b><small>Nothing leaves this PC</small></div></div>
        <button className="history-button" aria-label="History" title="History" aria-pressed={showHistory} disabled={!settings} onClick={() => openHistory(!showHistory)}><History size={18}/></button>
        <button className="gear-button" aria-label="Settings" title="Settings" aria-pressed={showSettings} disabled={!settings} onClick={() => openSettings(!showSettings)}><Gear size={18}/></button>
      </div>
    </header>

    {showHistory ? <div className="history-page">
      <HistoryPage changes={recorded} onBack={() => setShowHistory(false)}/>
      {notices}
    </div> : showSettings && settings ? <div className="settings-page">
      <SettingsPage settings={settings} onChange={setSettings} onError={settingsError} dialogOpen={folderDialogOpen} onBack={() => setShowSettings(false)} focus={settingsFocus}/>
      {notices}
    </div> : <>
    <section className="capture-panel">
      <div className="section-heading">
        <h1>Capture your screen</h1>
        <button className="delay-button" aria-expanded={showDelays} onClick={() => setShowDelays(!showDelays)}><Timer size={16}/>{delayLabel(delaySecs)}<ChevronDown size={14}/></button>
        {showDelays && <div className="delay-menu">{delays.map((value) => <button key={value} onClick={() => { setDelaySecs(value); setShowDelays(false) }}>{delayLabel(value)}{value === delaySecs && <Check size={14}/>}</button>)}</div>}
      </div>
      <p className="capture-help">Choose what you want to capture. Captures are saved on this PC automatically.</p>
      <div className="source-grid">{sources.map(({ label, icon: Icon, hint }) => <button key={label} className={`source-card ${source === label ? 'selected' : ''}`} aria-pressed={source === label} title={tooltip(sourceActions[label])} onClick={() => setSource(label)}><span className="source-icon"><Icon size={23}/></span><b>{label}</b><small>{hint}</small>{source === label && <span className="selected-dot"><Check size={12}/></span>}</button>)}</div>
      <button className="start-capture" disabled={capturing} title={tooltip(sourceActions[source])} onClick={() => takeCapture(source)}><Scissors size={18}/> {capturing ? 'Capturing…' : 'Start capture'}</button>
    </section>

    <section className="record-card">
      <div>
        <div className="record-head">
          <h2>{paused ? 'Paused: PC locked' : recordingTitles[phase]}</h2>
          <span className={recording ? 'recording-badge live' : 'recording-badge'}><CircleDot size={13}/>{recording || phase === 'saving' ? formatDuration(seconds) : phase === 'starting' ? 'Wait' : 'Ready'}</span>
          {microphone && (recording || phase === 'starting') && <span className="recording-badge live"><Mic size={13}/>Mic on</span>}
        </div>
        <p>Whole desktop (all monitors), MP4 at up to 30 FPS. Needs FFmpeg.</p>
      </div>
      <div className="audio-toggles">
        {([['System audio', systemAudio, setSystemAudio], ['Microphone', microphone, setMicrophone]] as const).map(([label, on, set]) => <button key={label} type="button" role="switch" aria-checked={on} className="toggle" disabled={phase !== 'idle'} onClick={() => set(!on)}><span className="toggle-track" aria-hidden="true"/>{label}</button>)}
      </div>
      <button className={`record-button ${recording ? 'stop' : ''}`} disabled={phase === 'starting' || phase === 'saving'} title={tooltip('recording')} onClick={() => toggleRecording()}>{recording ? <StopCircle size={18}/> : <Video size={18}/>} {phase === 'starting' ? 'Starting…' : phase === 'saving' ? 'Saving…' : recording ? 'Stop recording' : 'Start recording'}</button>
      {recorded && phase === 'idle' && savedLine(recorded, 'recordings')}
    </section>

    <div className="preview-column">
      <section className="preview-panel">
        <div className="preview-bar">
          <div><h2>Preview</h2>{capture && <span className="file-pill"><Image size={14}/> PNG • {capture.width} × {capture.height}</span>}</div>
          <button className="copy-button" disabled={!capture} onClick={copyCapture}><Copy size={16}/> Copy</button>
        </div>
        <div className="preview-body">
          {capture
            ? <><div className={`preview-frame ${capture.height > capture.width * 1.5 ? 'tall' : ''}`} key={capture.path}><img className="native-preview" src={convertFileSrc(capture.path)} alt="Captured screen"/></div>{savedLine(capture.path, 'pictures')}</>
            : <div className="preview-empty"><Image size={28}/><p>No capture yet</p></div>}
        </div>
      </section>

      {notices}
    </div>
    </>}
    {showWindowPicker && <div className="window-picker-overlay" role="dialog" aria-modal="true" aria-label="Choose a window to capture">
      <section className="window-picker">
        <div className="window-picker-head"><div><p className="eyebrow">WINDOW CAPTURE</p><h2>Choose a window</h2><p>Only visible, non-minimized windows are listed.</p></div><button aria-label="Close" onClick={() => setShowWindowPicker(false)}>×</button></div>
        <div className="window-list">{windows.map((target) => <button key={target.handle} onClick={() => captureSelectedWindow(target)}><AppWindow size={18}/><span><b>{target.title}</b><small>{target.width} × {target.height}</small></span></button>)}</div>
        <button className="window-picker-cancel" onClick={() => setShowWindowPicker(false)}>Cancel</button>
      </section>
    </div>}
  </main>
}

const view = window.__SNIP_VIEW__
if (view) document.body.classList.add(`${view}-view`)
createRoot(document.getElementById('root')!).render(view === 'region' ? <RegionOverlay /> : view === 'menu' ? <CaptureMenu /> : view === 'preview' ? <CapturePreview /> : <App />)

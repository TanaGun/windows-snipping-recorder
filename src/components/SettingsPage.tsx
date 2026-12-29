import { useEffect, useRef, useState, type MutableRefObject } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { ArrowLeft, Check, FolderOpen, Image, TriangleAlert, Video } from 'lucide-react'

export type ShortcutAction = 'menu' | 'region' | 'window' | 'fullScreen' | 'scrolling' | 'recording'
export type Folder = 'pictures' | 'recordings'
export type Appearance = 'light' | 'grey' | 'dark'
type FolderSetting = { path: string; isDefault: boolean }
export type ShortcutSetting = {
  action: ShortcutAction
  name: string
  /** As stored; null is off. */
  value: string | null
  label: string | null
  defaultValue: string
  refused: boolean
}
export type Settings = {
  pictures: FolderSetting
  recordings: FolderSetting
  shortcuts: ShortcutSetting[]
  notice: string | null
  options: {
    autoCopy: boolean
    showPreview: boolean
    pauseOnLock: boolean
    keepInTray: boolean
    nameFormat: string
    printScreenHintShown: boolean
    appearance: Appearance
  }
  nameFormats: { value: string; example: string }[]
  autostart: { on: boolean; note: string | null }
  /** A shortcut is Print Screen alone, and Windows may give that key to Snipping Tool. */
  snippingTool: boolean
}

export const printScreenSetting = 'turn off “Use the Print screen key to open screen capture” in Windows Settings, Accessibility, Keyboard'

const switches: { option: 'showPreview' | 'autoCopy' | 'pauseOnLock' | 'keepInTray'; title: string; help: string }[] = [
  { option: 'showPreview', title: 'Show a preview after a capture', help: 'A window with Copy, Show in folder and Close, unless SnipRecord is in front. Off: a notification.' },
  { option: 'autoCopy', title: 'Copy pictures automatically', help: 'Off: copy from the preview when you want to. On: every picture goes to the clipboard at once, except those over 50 million pixels.' },
  { option: 'pauseOnLock', title: 'Pause recording while the PC is locked', help: 'Records neither picture nor sound until you sign in again. Applies from the next recording.' },
  { option: 'keepInTray', title: 'Keep running in the tray when the window is closed', help: 'Off: closing the window quits SnipRecord.' },
]

function Switch({ title, help, on, onToggle }: { title: string; help: string; on: boolean; onToggle: () => void }) {
  return <div className="setting">
    <button type="button" role="switch" aria-checked={on} className="toggle" onClick={onToggle}><span className="toggle-track" aria-hidden="true"/><b>{title}</b></button>
    <p className="key-note">{help}</p>
  </div>
}

const appearances: [Appearance, string][] = [['light', 'Light'], ['grey', 'Grey'], ['dark', 'Dark']]

const folders: { folder: Folder; title: string; icon: typeof Image }[] = [
  { folder: 'pictures', title: 'Pictures folder (screenshots)', icon: Image },
  { folder: 'recordings', title: 'Videos folder (screen recordings)', icon: Video },
]
const modifierKeys = /^(Control|Shift|Alt|Meta|OS)(Left|Right)?$/

/** The physical key, so that the keyboard language does not matter. */
const chordOf = (event: KeyboardEvent) => [
  event.ctrlKey && 'Ctrl', event.altKey && 'Alt', event.shiftKey && 'Shift', event.metaKey && 'Win', event.code,
].filter(Boolean).join('+')

type Props = {
  settings: Settings
  onChange: (settings: Settings) => void
  onError: (message: string) => void
  /** Set while the Windows folder dialog is open. */
  dialogOpen: MutableRefObject<boolean>
  onBack: () => void
  /** The folder the page was opened for. */
  focus: Folder | null
}

export function SettingsPage({ settings, onChange, onError, dialogOpen, onBack, focus }: Props) {
  const body = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (focus) body.current?.querySelector<HTMLButtonElement>(`[data-folder=${focus}] button`)?.focus()
  }, [])
  const [editing, setEditing] = useState<ShortcutAction | null>(null)
  const [choosing, setChoosing] = useState(false)

  const change = async (failure: string, command: string, args: Record<string, unknown>) => {
    try {
      onChange(await invoke<Settings>(command, args))
      onError('')
    } catch (error) {
      onError(`${failure}: ${String(error)}`)
      onChange(await invoke<Settings>('get_settings'))
    }
  }
  const setShortcut = (action: ShortcutAction, shortcut: string | null) =>
    change('Shortcut not changed', 'set_shortcut', { action, shortcut })
  const setFolder = (folder: Folder, path: string | null) =>
    change('Folder not changed', 'set_folder', { folder, path })

  const chooseFolder = async (folder: Folder) => {
    dialogOpen.current = true
    setChoosing(true)
    try {
      const path = await invoke<string | null>('pick_folder', { folder })
      if (path !== null) await setFolder(folder, path)
    } catch (error) {
      onError(`Folder not changed: ${String(error)}`)
    } finally {
      dialogOpen.current = false
      setChoosing(false)
    }
  }
  const openFolder = (folder: Folder) =>
    invoke('open_folder', { folder }).catch((error) => onError(`Could not open the folder: ${String(error)}`))

  // While new keys are being pressed, no shortcut is registered.
  useEffect(() => {
    if (!editing) return
    invoke('suspend_shortcuts')
    let chord: { code: string; value: string } | null = null
    let chosen = false
    const onKeyDown = (event: KeyboardEvent) => {
      event.preventDefault()
      event.stopPropagation()
      if (event.repeat || modifierKeys.test(event.code)) return
      if (chordOf(event) === 'Escape') setEditing(null)
      else chord = { code: event.code, value: chordOf(event) }
    }
    // Applied on release, so that a key still held cannot trigger the new shortcut.
    const onKeyUp = (event: KeyboardEvent) => {
      event.preventDefault()
      // A release without a press: Windows only reports that for Print Screen, and for a combination that another
      // program holds. It is tried, so that the refusal is shown.
      const unseen = event.code === 'PrintScreen' || (!modifierKeys.test(event.code)
        && (event.ctrlKey || event.altKey || event.metaKey || /^F\d+$/.test(event.code)))
      const value = chord?.code === event.code ? chord.value : unseen && !chord ? chordOf(event) : null
      if (value === null || chosen) return
      chosen = true
      setEditing(null)
      void setShortcut(editing, value)
    }
    const cancel = () => setEditing(null)
    window.addEventListener('keydown', onKeyDown, true)
    window.addEventListener('keyup', onKeyUp, true)
    window.addEventListener('blur', cancel)
    // Minimising does not blur the page.
    const watch = window.setInterval(async () => { if (await invoke<boolean>('window_minimised')) cancel() }, 300)
    return () => {
      window.clearInterval(watch)
      window.removeEventListener('keydown', onKeyDown, true)
      window.removeEventListener('keyup', onKeyUp, true)
      window.removeEventListener('blur', cancel)
      // A chosen shortcut registers them all again by itself.
      if (!chosen) void invoke<Settings>('resume_shortcuts').then(onChange)
    }
  }, [editing])

  return <>
    <div className="settings-head">
      <button className="plain-button" onClick={onBack}><ArrowLeft size={15}/> Back</button>
      <h1>Settings</h1>
    </div>
    <div className="settings-body" ref={body}>
      <section className="settings-card save-folders">
        <h2>Save folders</h2>
        <p>New files go directly into the folder. Files already saved are not moved. A change during a recording applies to the next one.</p>
        <div className="folder-pair">
          {folders.map(({ folder, title, icon: Icon }) => <div className="setting" key={folder} data-folder={folder}>
            <b><Icon size={14} aria-hidden="true"/> {title}{settings[folder].isDefault && <small>Default</small>}</b>
            <p className="folder-path">{settings[folder].path}</p>
            <div className="setting-buttons">
              <button className="plain-button" aria-label={`Change: ${title}`} disabled={choosing} onClick={() => chooseFolder(folder)}>Change</button>
              <button className="plain-button" aria-label={`Open folder: ${title}`} onClick={() => openFolder(folder)}><FolderOpen size={13}/> Open folder</button>
              <button className="plain-button" aria-label={`Use default: ${title}`} disabled={choosing || settings[folder].isDefault} onClick={() => setFolder(folder, null)}>Use default</button>
            </div>
          </div>)}
        </div>
      </section>
      <section className="settings-card appearance">
        <h2 id="appearance-title">Appearance</h2>
        <div className="modes" role="radiogroup" aria-labelledby="appearance-title">
          {appearances.map(([value, name]) => <label key={value} className="mode">
            <input type="radio" name="appearance" value={value} checked={settings.options.appearance === value} onChange={() => void change('Setting not changed', 'set_appearance', { appearance: value })}/>
            {/* In the colours of its own mode. */}
            <span className="mode-sample" data-theme={value} aria-hidden="true"><i>Aa</i><i/></span>
            <b>{name}</b>
            <Check className="mode-check" size={15} aria-hidden="true"/>
          </label>)}
        </div>
      </section>
      <div className="settings-column">
      <section className="settings-card">
        <h2>Capture and recording</h2>
        {switches.slice(0, 3).map(({ option, title, help }) => <Switch key={option} title={title} help={help} on={settings.options[option]} onToggle={() => void change('Setting not changed', 'set_option', { option, value: !settings.options[option] })}/>)}
        <div className="setting">
          <b>File names</b>
          <select aria-label="File name format" value={settings.options.nameFormat} onChange={(event) => void change('Setting not changed', 'set_name_format', { format: event.target.value })}>
            {settings.nameFormats.map(({ value, example }) => <option key={value} value={value}>{example}</option>)}
          </select>
          <p className="key-note">An example of a picture's name. Recordings end in .mp4. Existing files are not renamed.</p>
        </div>
      </section>
      <section className="settings-card">
        <h2>Tray and startup</h2>
        {switches.slice(3).map(({ option, title, help }) => <Switch key={option} title={title} help={help} on={settings.options[option]} onToggle={() => void change('Setting not changed', 'set_option', { option, value: !settings.options[option] })}/>)}
        <Switch title="Start with Windows" help="Starts in the tray when you sign in. The microphone is off." on={settings.autostart.on} onToggle={() => void change('Setting not changed', 'set_autostart', { on: !settings.autostart.on })}/>
        {settings.autostart.note && <p className="refused"><TriangleAlert size={12}/> {settings.autostart.note} Switch it on to register this copy.</p>}
      </section>
      </div>
      <section className="settings-card">
        <h2>Keyboard shortcuts</h2>
        <p>Shortcuts work only while SnipRecord is open, also when it is minimised. To change one, press Change and then the new keys. Esc cancels.</p>
        {settings.shortcuts.map((shortcut) => <div className="setting shortcut" key={shortcut.action} data-action={shortcut.action}>
          <b>{shortcut.name}</b>
          <kbd className={editing === shortcut.action ? 'listening' : ''}>{editing === shortcut.action ? 'Press keys…' : shortcut.label ?? 'Off'}</kbd>
          <div className="setting-buttons">
            <button className="plain-button" onClick={() => setEditing(editing === shortcut.action ? null : shortcut.action)}>{editing === shortcut.action ? 'Cancel' : 'Change'}</button>
            <button className="plain-button" disabled={shortcut.value === null} onClick={() => { setEditing(null); void setShortcut(shortcut.action, null) }}>Clear</button>
            <button className="plain-button" disabled={shortcut.value === shortcut.defaultValue && !shortcut.refused} onClick={() => { setEditing(null); void setShortcut(shortcut.action, shortcut.defaultValue) }}>Reset</button>
          </div>
          {shortcut.value === 'PrintScreen' && settings.snippingTool && <p className="refused"><TriangleAlert size={12}/> Snipping Tool may open instead: {printScreenSetting}.</p>}
          {shortcut.value === 'PrintScreen' && !settings.snippingTool && <p className="key-note">While SnipRecord has this key, Print Screen no longer copies the screen by itself.</p>}
          {shortcut.refused && <p className="refused"><TriangleAlert size={12}/> Not working: Windows refused it, because another program or Windows itself is using it.{shortcut.value === 'PrintScreen' && ` To free it, ${printScreenSetting}. Other programs, such as OneDrive, can also hold it.`}</p>}
        </div>)}
      </section>
    </div>
  </>
}

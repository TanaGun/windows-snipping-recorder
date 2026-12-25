import { useEffect, useState, type MutableRefObject } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { ArrowLeft, FolderOpen, TriangleAlert } from 'lucide-react'

export type ShortcutAction = 'region' | 'window' | 'fullScreen' | 'scrolling' | 'recording'
type Folder = 'pictures' | 'recordings'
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
}

const folders: { folder: Folder; title: string }[] = [
  { folder: 'pictures', title: 'Pictures' },
  { folder: 'recordings', title: 'Recordings' },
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
}

export function SettingsPage({ settings, onChange, onError, dialogOpen, onBack }: Props) {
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
    <div className="settings-body">
      <section className="settings-card">
        <h2>Save folders</h2>
        <p>New files go directly into the folder. Files already saved are not moved. A change during a recording applies to the next one.</p>
        {folders.map(({ folder, title }) => <div className="setting" key={folder} data-folder={folder}>
          <b>{title}{settings[folder].isDefault && <small>Default</small>}</b>
          <p className="folder-path">{settings[folder].path}</p>
          <div className="setting-buttons">
            <button className="plain-button" disabled={choosing} onClick={() => chooseFolder(folder)}>Change</button>
            <button className="plain-button" onClick={() => openFolder(folder)}><FolderOpen size={13}/> Open folder</button>
            <button className="plain-button" disabled={choosing || settings[folder].isDefault} onClick={() => setFolder(folder, null)}>Use default</button>
          </div>
        </div>)}
      </section>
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
          {shortcut.value?.endsWith('PrintScreen') && <p className="key-note">If Snipping Tool opens instead, turn off “Use the Print screen key to open screen capture” in Windows Settings, Accessibility, Keyboard.</p>}
          {shortcut.refused && <p className="refused"><TriangleAlert size={12}/> Not working: Windows refused it, because another program or Windows itself is using it.</p>}
        </div>)}
      </section>
    </div>
  </>
}

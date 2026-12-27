import { useEffect, useRef, useState } from 'react'
import { Channel, invoke } from '@tauri-apps/api/core'
import { AppWindow, Monitor, MoveVertical, Scissors, StopCircle, Video, X } from 'lucide-react'
import type { ShortcutAction } from './SettingsPage'

const items: { action: ShortcutAction | null; label: string; icon: typeof Scissors }[] = [
  { action: 'region', label: 'Region', icon: Scissors },
  { action: 'window', label: 'Window', icon: AppWindow },
  { action: 'fullScreen', label: 'Full screen', icon: Monitor },
  { action: 'scrolling', label: 'Scrolling', icon: MoveVertical },
  { action: 'recording', label: 'Record', icon: Video },
  { action: null, label: 'Close', icon: X },
]

const choose = (action: ShortcutAction | null) => void invoke('menu_choose', { action })

export function CaptureMenu() {
  const [recording, setRecording] = useState(false)
  const [selected, setSelected] = useState(0)
  const buttons = useRef<(HTMLButtonElement | null)[]>([])

  useEffect(() => {
    const channel = new Channel<{ recording: boolean }>()
    // Sent each time the menu appears.
    channel.onmessage = (state) => {
      setRecording(state.recording)
      setSelected(0)
      buttons.current[0]?.focus()
    }
    void invoke('menu_listen', { channel })
  }, [])

  useEffect(() => {
    const move = (to: number) => {
      const next = (to + items.length) % items.length
      setSelected(next)
      buttons.current[next]?.focus()
    }
    const onKeyDown = (event: KeyboardEvent) => {
      const digit = /^(?:Digit|Numpad)([1-5])$/.exec(event.code)
      const plain = !(event.ctrlKey || event.altKey || event.metaKey)
      if (event.key === 'Escape') choose(null)
      else if (digit && plain) { if (!event.repeat) choose(items[Number(digit[1]) - 1].action) }
      else if (event.key === 'ArrowRight' || event.key === 'ArrowDown') move(selected + 1)
      else if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') move(selected - 1)
      else if (event.key === 'Tab') move(selected + (event.shiftKey ? -1 : 1))
      else if (event.key === 'Enter' || event.key === ' ') { if (!event.repeat) choose(items[selected].action) }
      else return
      event.preventDefault()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [selected])

  return <div className="capture-menu" role="menu" aria-label="Choose a capture mode" onContextMenu={(event) => event.preventDefault()}>
    {items.map(({ action, label, icon }, index) => {
      const stop = action === 'recording' && recording
      const Icon = stop ? StopCircle : icon
      return <button key={label} ref={(button) => { buttons.current[index] = button }} role="menuitem"
        className={`${selected === index ? 'selected' : ''} ${stop ? 'stop' : ''}`}
        onMouseEnter={() => { setSelected(index); buttons.current[index]?.focus() }} onClick={() => choose(action)}>
        <Icon size={22}/><span>{stop ? 'Stop' : label}</span>{action && <kbd>{index + 1}</kbd>}
      </button>
    })}
  </div>
}

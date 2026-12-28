import { useRef } from 'react'
import { ArrowUpRight, Crop, EyeOff, Highlighter, MousePointer2, Pen, Redo2, Square, Trash2, Type, Undo2, ZoomIn, ZoomOut } from 'lucide-react'
import { colors, type Tool } from './paint'
import type { ZoomTo } from './EditorSheet'

const tools: [Tool, string, string, typeof Pen][] = [
  ['select', 'Select', 'Select: move and change what you drew', MousePointer2],
  ['crop', 'Crop', 'Crop: keep the part you drag over', Crop],
  ['pen', 'Pen', 'Pen', Pen],
  ['highlight', 'Highlighter', 'Highlighter', Highlighter],
  ['arrow', 'Arrow', 'Arrow', ArrowUpRight],
  ['rect', 'Rectangle', 'Rectangle', Square],
  ['text', 'Text', 'Text: click, type, then Esc or Ctrl+Enter', Type],
  ['hide', 'Hide', 'Hide: cover an area in the chosen colour', EyeOff]
]
const levels = ['Thin', 'Medium', 'Thick']

export type FontFamily = { name: string; thai: boolean }

type Props = {
  inert: boolean
  tool: Tool | null
  color: string
  level: number
  /** The font list, shown only when it matters; its place is kept, so the picture stays put. */
  family: string
  families: FontFamily[]
  showFonts: boolean
  zoom: { ratio: number; fit: boolean }
  canUndo: boolean
  canRedo: boolean
  canDiscard: boolean
  onTool: (tool: Tool) => void
  onColor: (color: string) => void
  onLevel: (level: number) => void
  onFamily: (family: string) => void
  onZoom: (to: ZoomTo) => void
  onUndo: () => void
  onRedo: () => void
  onDiscard: () => void
}

export function Toolbar(props: Props) {
  // Chosen with the mouse, the list gives the keyboard back to the picture or the text.
  const pointed = useRef(false)
  const giveBack = (list: HTMLSelectElement) => {
    list.blur()
    document.querySelector<HTMLTextAreaElement>('.edit-sheet textarea')?.focus()
  }
  const options = (thai: boolean) => props.families.filter((family) => family.thai === thai)
    .map(({ name }) => <option key={name} value={name}>{name}</option>)
  // The text being typed keeps the focus, so that a colour or size applies to it.
  return <div className="edit-tools" role="toolbar" aria-label="Editing tools" inert={props.inert}
    onMouseDown={(event) => { if (!(event.target instanceof HTMLSelectElement)) event.preventDefault() }}>
    <div>
      {tools.map(([tool, label, hint, Icon]) => <button key={tool} type="button" aria-label={label} title={hint} aria-pressed={props.tool === tool} onClick={() => props.onTool(tool)}><Icon size={15}/></button>)}
    </div>
    <div>
      {colors.map(([label, value]) => <button key={value} type="button" className="swatch" aria-label={label} title={label} aria-pressed={props.color === value} onClick={() => props.onColor(value)}><span style={{ background: value }}/></button>)}
    </div>
    <div>
      {levels.map((label, index) => <button key={label} type="button" className="level" aria-label={label} title={`${label} lines and text`} aria-pressed={props.level === index} onClick={() => props.onLevel(index)}><span style={{ width: 4 + index * 4, height: 4 + index * 4 }}/></button>)}
    </div>
    <div>
      <button type="button" aria-label="Undo" title="Undo (Ctrl+Z)" disabled={!props.canUndo} onClick={props.onUndo}><Undo2 size={15}/></button>
      <button type="button" aria-label="Redo" title="Redo (Ctrl+Y)" disabled={!props.canRedo} onClick={props.onRedo}><Redo2 size={15}/></button>
      <button type="button" aria-label="Discard all edits" title="Discard all edits (Undo brings them back)" disabled={!props.canDiscard} onClick={props.onDiscard}><Trash2 size={15}/></button>
    </div>
    <div role="group" aria-label="Zoom">
      <button type="button" aria-label="Zoom out" title="Zoom out (Ctrl+wheel)" disabled={props.zoom.fit} onClick={() => props.onZoom('out')}><ZoomOut size={15}/></button>
      <output aria-label="Zoom level">{Math.round(props.zoom.ratio * 100)}%</output>
      <button type="button" aria-label="Zoom in" title="Zoom in (Ctrl+wheel)" disabled={props.zoom.ratio > 3.999} onClick={() => props.onZoom('in')}><ZoomIn size={15}/></button>
      <button type="button" className="word" aria-label="Fit to width" title="Fit to width (Ctrl+0)" aria-pressed={props.zoom.fit} onClick={() => props.onZoom('fit')}>Fit</button>
      <button type="button" className="word" aria-label="Actual size, 100%" title="Actual size: 100%" aria-pressed={!props.zoom.fit && Math.abs(props.zoom.ratio - 1) < 0.001} onClick={() => props.onZoom('full')}>1:1</button>
    </div>
    <select className="font" aria-label="Font" title={`Font: ${props.family || 'Default (Segoe UI)'}`} value={props.family} style={{ visibility: props.showFonts ? 'visible' : 'hidden' }}
      onPointerDown={() => { pointed.current = true }}
      onKeyDown={(event) => {
        // A list opened with the mouse and closed without a change says nothing, but still has
        // the keyboard: the first key goes back to where it came from.
        const given = pointed.current ? !['Tab', 'Shift', 'Control', 'Alt', 'Meta'].includes(event.key) : event.key === 'Escape' || event.key === 'Enter'
        if (!given) return
        if (event.key === 'Escape' || event.key === 'Enter') event.preventDefault()
        event.stopPropagation()
        giveBack(event.currentTarget)
      }}
      onBlur={() => { pointed.current = false }}
      onChange={(event) => {
        props.onFamily(event.target.value)
        if (pointed.current) giveBack(event.target)
      }}>
      <option value="">Default (Segoe UI)</option>
      <optgroup label="With Thai letters">{options(true)}</optgroup>
      <optgroup label="Without Thai letters">{options(false)}</optgroup>
    </select>
  </div>
}

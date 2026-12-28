import { ArrowUpRight, Crop, EyeOff, Highlighter, Pen, Redo2, Square, Trash2, Type, Undo2 } from 'lucide-react'
import { colors, type Tool } from './paint'

const tools: [Tool, string, string, typeof Pen][] = [
  ['crop', 'Crop', 'Crop: keep the part you drag over', Crop],
  ['pen', 'Pen', 'Pen', Pen],
  ['highlight', 'Highlighter', 'Highlighter', Highlighter],
  ['arrow', 'Arrow', 'Arrow', ArrowUpRight],
  ['rect', 'Rectangle', 'Rectangle', Square],
  ['text', 'Text', 'Text: click, type, then Esc or Ctrl+Enter', Type],
  ['hide', 'Hide', 'Hide: cover an area in the chosen colour', EyeOff]
]
const levels = ['Thin', 'Medium', 'Thick']

type Props = {
  inert: boolean
  tool: Tool | null
  color: string
  level: number
  canUndo: boolean
  canRedo: boolean
  canDiscard: boolean
  onTool: (tool: Tool) => void
  onColor: (color: string) => void
  onLevel: (level: number) => void
  onUndo: () => void
  onRedo: () => void
  onDiscard: () => void
}

export function Toolbar(props: Props) {
  // The text being typed keeps the focus, so that a colour or size applies to it.
  return <div className="edit-tools" role="toolbar" aria-label="Editing tools" inert={props.inert} onMouseDown={(event) => event.preventDefault()}>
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
  </div>
}

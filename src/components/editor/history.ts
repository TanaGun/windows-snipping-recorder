// Undo and redo. Every step keeps the whole list of edits, which are never changed in
// place, so that one step can add, move, restyle or remove any of them.

import type { Op } from './paint.ts'

export type History = { past: Op[][]; now: Op[]; next: Op[][] }

export const start: History = { past: [], now: [], next: [] }

/** A new step. With `merge` it becomes part of the step before, as a held arrow key does. */
export const change = (history: History, now: Op[], merge = false): History =>
  ({ past: merge ? history.past : [...history.past, history.now], now, next: [] })

export const undo = (history: History): History => history.past.length
  ? { past: history.past.slice(0, -1), now: history.past[history.past.length - 1], next: [...history.next, history.now] }
  : history

export const redo = (history: History): History => history.next.length
  ? { past: [...history.past, history.now], now: history.next[history.next.length - 1], next: history.next.slice(0, -1) }
  : history

/** Whether there are edits that the file saved last does not have. */
export const unsaved = (now: Op[], saved: Op[]) =>
  now.length > 0 && (now.length !== saved.length || now.some((op, i) => op !== saved[i]))

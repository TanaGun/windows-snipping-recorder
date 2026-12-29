// The rules of the editor that need no window: selecting, moving, resizing, zoom steps and
// undo. Run with `npm run test`; Node 22.18 or newer reads the TypeScript itself.

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { bounds, handleAt, handles, hit, inReach, move, nextZoom, resize, topmost } from '../src/components/editor/geometry.ts'
import { change, redo, start, undo, unsaved } from '../src/components/editor/history.ts'
import { textLine, type Context, type Op, type Shape } from '../src/components/editor/paint.ts'

// Every letter is 10 wide; 20 above the baseline and 5 below it.
const context = (above = 20, below = 5) => ({
  save() {}, restore() {},
  measureText: (text: string) => ({
    width: text.length * 10,
    fontBoundingBoxAscent: above, fontBoundingBoxDescent: below,
    actualBoundingBoxAscent: above, actualBoundingBoxDescent: below
  })
}) as unknown as Context

const style = { color: '#000000', width: 6 }
const rect: Shape = { id: 1, tool: 'rect', from: { x: 100, y: 100 }, to: { x: 200, y: 160 }, ...style }
const arrow: Shape = { id: 2, tool: 'arrow', from: { x: 0, y: 0 }, to: { x: 100, y: 0 }, ...style }
const cover: Shape = { id: 3, tool: 'hide', box: { x: 10, y: 10, width: 50, height: 40 }, color: '#000000' }
const pen: Shape = { id: 4, tool: 'pen', points: [{ x: 0, y: 0 }, { x: 50, y: 50 }], ...style }
const text: Shape = { id: 5, tool: 'text', at: { x: 300, y: 300 }, text: 'abc\nabcdef', color: '#000000', size: 18, family: '' }

test('a click finds a line or a filled shape, with some tolerance', () => {
  assert.ok(hit(context(), rect, { x: 150, y: 107 }, 5))
  assert.ok(!hit(context(), rect, { x: 150, y: 130 }, 5), 'the inside of a rectangle is not part of it')
  assert.ok(hit(context(), arrow, { x: 50, y: 7 }, 5))
  assert.ok(!hit(context(), arrow, { x: 50, y: 20 }, 5))
  assert.ok(hit(context(), arrow, { x: 80, y: 8 }, 0), 'the head')
  assert.ok(hit(context(), cover, { x: 35, y: 30 }, 0))
  assert.ok(hit(context(), pen, { x: 28, y: 22 }, 5))
  assert.ok(!hit(context(), pen, { x: 40, y: 10 }, 5))
  assert.ok(hit(context(), text, { x: 350, y: 340 }, 0))
  assert.ok(!hit(context(), text, { x: 400, y: 340 }, 5))
})

test('the one drawn last is on top, and a crop cannot be selected', () => {
  const under: Shape = { ...cover, id: 9 }
  const ops: Op[] = [under, cover, { id: 8, tool: 'crop', box: { x: 0, y: 0, width: 400, height: 400 } }]
  assert.equal(topmost(context(), ops, { x: 20, y: 20 }, 5), cover)
  assert.equal(topmost(context(), ops, { x: 390, y: 390 }, 5), undefined)
})

test('moving moves every point and changes nothing in place', () => {
  assert.deepEqual(move(pen, 5, -2), { ...pen, points: [{ x: 5, y: -2 }, { x: 55, y: 48 }] })
  assert.deepEqual(move(cover, 1, 1), { ...cover, box: { x: 11, y: 11, width: 50, height: 40 } })
  assert.deepEqual(move(text, 10, 0), { ...text, at: { x: 310, y: 300 } })
  assert.deepEqual(cover.tool === 'hide' && cover.box, { x: 10, y: 10, width: 50, height: 40 })
})

test('a shape cannot be moved out of the part kept', () => {
  const crop = { x: 0, y: 0, width: 400, height: 400 }
  assert.deepEqual(inReach(context(), cover, -500, 0, crop), [-52, 0])
  assert.deepEqual(inReach(context(), cover, 500, 500, crop), [382, 382])
  assert.deepEqual(inReach(context(), cover, 3, -4, crop), [3, -4])
  // One that a crop has left outside is not forced back, only kept from going further.
  const outside: Shape = { ...cover, box: { x: 500, y: 10, width: 50, height: 40 } }
  assert.deepEqual(inReach(context(), outside, 5, 0, crop), [0, 0])
})

test('covers stay on whole pixels and never empty, also turned inside out', () => {
  assert.equal(handles(cover).length, 8)
  assert.deepEqual(resize(cover, 4, { x: 90.6, y: 70.2 }), { ...cover, box: { x: 10, y: 10, width: 81, height: 60 } })
  assert.deepEqual(resize(cover, 4, { x: 0.4, y: 0.4 }), { ...cover, box: { x: 0, y: 0, width: 10, height: 10 } })
  assert.deepEqual(resize(cover, 3, { x: 10, y: 999 }), { ...cover, box: { x: 10, y: 10, width: 1, height: 40 } })
})

test('a rectangle is resized by its sides and corners, an arrow by its ends', () => {
  assert.deepEqual(resize(rect, 0, { x: 90, y: 80 }), { ...rect, from: { x: 90, y: 80 }, to: { x: 200, y: 160 } })
  assert.deepEqual(resize(rect, 3, { x: 250, y: 0 }), { ...rect, from: { x: 100, y: 100 }, to: { x: 250, y: 160 } })
  assert.equal(handles(arrow).length, 2)
  assert.deepEqual(resize(arrow, 1, { x: 40.4, y: 30 }), { ...arrow, to: { x: 40, y: 30 } })
  assert.deepEqual(resize(arrow, 0, { x: -5, y: 5 }), { ...arrow, from: { x: -5, y: 5 } })
  assert.equal(handles(pen).length + handles(text).length, 0)
})

test('a small shape keeps room in its middle to move it by', () => {
  const small: Shape = { ...cover, box: { x: 0, y: 0, width: 12, height: 12 } }
  assert.equal(handleAt(small, { x: 1, y: 1 }, 9), 0)
  assert.equal(handleAt(small, { x: 6, y: 6 }, 9), -1)
})

test('lines are as high as before, and higher for a tall font', () => {
  assert.deepEqual(textLine(context(20, 5), 30, ''), { height: 42, baseline: 28 })
  assert.deepEqual(textLine(context(40, 20), 30, 'Tall'), { height: 60, baseline: 40 })
  assert.equal(bounds(context(), text).width, 60)
  assert.equal(bounds(context(), text).height, 50)
})

test('zoom goes through 100% to 400% and back to fit', () => {
  assert.equal(nextZoom(0.4, 'in'), 1)
  assert.equal(nextZoom(1, 'in'), 1.5)
  assert.equal(nextZoom(3, 'in'), 4)
  assert.equal(nextZoom(4, 'in'), 4)
  assert.equal(nextZoom(4, 'out'), 3)
  assert.equal(nextZoom(1.5, 'out'), 1)
  assert.equal(nextZoom(1, 'out'), 'fit')
})

test('every change is one step, and a merged one is part of the step before', () => {
  let history = change(start, [rect])
  history = change(history, [move(rect, 1, 0)])
  history = change(history, [move(rect, 2, 0)], true)
  assert.equal(history.past.length, 2)
  history = undo(history)
  assert.deepEqual(history.now, [rect])
  history = redo(history)
  assert.deepEqual(history.now, [move(rect, 2, 0)])
  assert.equal(redo(history), history)
  assert.equal(undo(start), start)
  assert.equal(change(undo(history), []).next.length, 0)
})

test('unsaved is what differs from the file saved last', () => {
  assert.ok(!unsaved([], []))
  assert.ok(!unsaved([], [rect]), 'the picture as captured is saved already')
  assert.ok(unsaved([rect], []))
  assert.ok(!unsaved([rect], [rect]))
  assert.ok(unsaved([move(rect, 1, 0)], [rect]))
  assert.ok(unsaved([rect, pen], [pen, rect]), 'the order shows in the picture')
})

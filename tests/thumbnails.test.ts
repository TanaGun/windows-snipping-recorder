import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createThumbnails } from '../src/components/thumbnails.ts'

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))

test('thumbnails that Windows keeps waiting do not stop the others', async () => {
  const answers = new Map<number, (bytes: ArrayBuffer) => void>()
  const thumbnails = createThumbnails((id) => new Promise((resolve) => answers.set(id, resolve)), 20)
  const made: number[] = []
  for (let id = 1; id <= 7; id++) thumbnails.ask(String(id), id, () => made.push(id))
  // Three at a time.
  assert.deepEqual([...answers.keys()], [1, 2, 3])
  await wait(70)
  // None has answered: the others are asked for all the same, and each only once.
  assert.deepEqual([...answers.keys()], [1, 2, 3, 4, 5, 6, 7])
  answers.get(7)!(new ArrayBuffer(1))
  await wait(5)
  assert.deepEqual(made, [7])
  // A late answer is still used.
  answers.get(1)!(new ArrayBuffer(1))
  await wait(5)
  assert.deepEqual(made, [7, 1])
  assert.ok(thumbnails.get('1'))
  thumbnails.close()
})

test('answers in time keep the number at three', async () => {
  const answers: ((bytes: ArrayBuffer) => void)[] = []
  const thumbnails = createThumbnails(() => new Promise((resolve) => answers.push(resolve)), 1000)
  for (let id = 1; id <= 8; id++) thumbnails.ask(String(id), id, () => {})
  for (let done = 0; done < 8; done++) {
    assert.equal(answers.length, Math.min(8, done + 3))
    answers[done](new ArrayBuffer(1))
    await wait(1)
  }
  thumbnails.close()
})

test('only a few are left waiting for Windows', async () => {
  const answers: ((bytes: ArrayBuffer) => void)[] = []
  const thumbnails = createThumbnails(() => new Promise((resolve) => answers.push(resolve)), 5)
  for (let id = 1; id <= 20; id++) thumbnails.ask(String(id), id, () => {})
  await wait(150)
  // Three workers and eight that wait.
  assert.equal(answers.length, 11)
  answers[0](new ArrayBuffer(1))
  await wait(5)
  assert.equal(answers.length, 12)
  thumbnails.close()
})

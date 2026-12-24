export function formatDuration(totalSeconds: number): string {
  const parts = [Math.floor(totalSeconds / 3600), Math.floor(totalSeconds / 60) % 60, totalSeconds % 60]
  return parts.map((part) => String(part).padStart(2, '0')).join(':')
}

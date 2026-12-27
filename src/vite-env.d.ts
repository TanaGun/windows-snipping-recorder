/// <reference types="vite/client" />

interface Window {
  /** Set by Rust before the page loads in secondary windows. */
  __SNIP_VIEW__?: 'region' | 'menu'
}

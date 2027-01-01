const MOBILE_MEDIA_QUERY = '(max-width: 767px)'
const TOUCH_MEDIA_QUERY = '(hover: none)'

function watchMediaQuery(query: string): () => boolean {
  const mql = typeof window !== 'undefined' && typeof window.matchMedia === 'function' ? window.matchMedia(query) : null
  let matches = $state(mql?.matches ?? false)
  mql?.addEventListener('change', (event) => {
    matches = event.matches
  })
  return () => matches
}

export const isMobile = watchMediaQuery(MOBILE_MEDIA_QUERY)
export const isTouch = watchMediaQuery(TOUCH_MEDIA_QUERY)

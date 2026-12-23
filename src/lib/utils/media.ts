import { fileExtension } from './paths'

// Formats the WebView renders natively via asset:// → <img>/<audio>/<video>.
// Other binary files fall through to the generic "cannot display" surface.
export type MediaKind = 'image' | 'audio' | 'video'

// mov/mkv playback is codec-dependent on Linux (WebKitGTK). Listed
// optimistically; MediaViewer shows an alert if decoding fails.
export const MEDIA_MIME_TYPES: Record<string, `${MediaKind}/${string}`> = {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  gif: 'image/gif',
  bmp: 'image/bmp',
  ico: 'image/x-icon',
  webp: 'image/webp',
  avif: 'image/avif',
  mp3: 'audio/mpeg',
  wav: 'audio/wav',
  ogg: 'audio/ogg',
  flac: 'audio/flac',
  m4a: 'audio/mp4',
  aac: 'audio/aac',
  opus: 'audio/ogg',
  mp4: 'video/mp4',
  webm: 'video/webm',
  mov: 'video/quicktime',
  mkv: 'video/x-matroska'
}

export function mediaKind(filePath: string): MediaKind | null {
  const ext = fileExtension(filePath)
  if (!Object.hasOwn(MEDIA_MIME_TYPES, ext)) return null
  const mime = MEDIA_MIME_TYPES[ext]
  if (mime.startsWith('image/')) return 'image'
  if (mime.startsWith('audio/')) return 'audio'
  if (mime.startsWith('video/')) return 'video'
  return null
}

/** SVG draws as an image but stays editable XML: never a media kind or binary. */
export function isSvgFile(filePath: string): boolean {
  return fileExtension(filePath) === 'svg'
}

/** Files an `<img>` can show, SVG included. */
export function isImageFile(filePath: string): boolean {
  return mediaKind(filePath) === 'image' || isSvgFile(filePath)
}

export function mediaMimeType(filePath: string): string {
  const ext = fileExtension(filePath)
  if (isSvgFile(filePath)) return 'image/svg+xml'
  return Object.hasOwn(MEDIA_MIME_TYPES, ext) ? MEDIA_MIME_TYPES[ext] : 'application/octet-stream'
}

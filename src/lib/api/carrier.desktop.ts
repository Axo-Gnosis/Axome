import { Channel, invoke } from '@tauri-apps/api/core'
import type { Carrier, CloseReason } from './carrier'
import { DISCONNECTED, MAX_FRAME_BYTES, utf8ByteLength } from './client.protocol'

/** A pipe belongs to this document. A subsequent pipe_open revokes the previous one. */
export const desktopCarrier: Carrier = {
  async openControl(on, start) {
    const messages = new Channel<string>()
    let closed = false
    let buffered = 0
    function close(reason?: CloseReason) {
      if (closed) return
      closed = true
      messages.onmessage = () => {}
      on.close(reason)
    }
    messages.onmessage = (message) => {
      if (!/^\s*\{\s*"closed"\s*:/.test(message)) return on.text(message)
      close(JSON.parse(message).closed?.reason === 'quit' ? 'quit' : undefined)
    }
    const connectionId = await invoke<string>('pipe_open', { messages, start })
    return {
      connectionId,
      close: () => close(),
      bufferedAmount: () => buffered,
      send(text) {
        if (closed) throw new Error(DISCONNECTED)
        const length = utf8ByteLength(text)
        buffered += length
        void invoke('pipe_send', { text })
          .catch(() => close())
          .finally(() => {
            buffered -= length
          })
      }
    }
  },
  async openStream(_connectionId, open, on) {
    const frames = new Channel<ArrayBuffer>()
    let closed = false
    function finish() {
      if (closed) return
      closed = true
      frames.onmessage = () => {}
      on.close()
    }
    frames.onmessage = (frame) => {
      if (!frame.byteLength) finish()
      else on.frame(new Uint8Array(frame))
    }
    const stream = await invoke<number>('pipe_stream_open', { open, frames })
    const headers = { 'x-axome-stream': String(stream) }
    let writes = Promise.resolve()
    let buffered = 0
    function close() {
      if (closed) return
      finish()
      void invoke('pipe_stream_close', { stream }).catch(() => {})
    }
    return {
      close,
      send(frame) {
        if (buffered + frame.length > MAX_FRAME_BYTES)
          return Promise.reject(new Error('Stream send exceeds protocol byte budget'))
        buffered += frame.length
        const write = writes
          .then(() => {
            if (closed) throw new Error(DISCONNECTED)
            return invoke<void>('pipe_stream_send', frame, { headers })
          })
          .finally(() => {
            buffered -= frame.length
          })
        writes = write.catch(close)
        return write
      }
    }
  }
}

import type { Carrier, ControlLink, StreamLink } from './carrier'
import { DISCONNECTED, MAX_FRAME_BYTES } from './client.protocol'

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i

export function createWebCarrier(origin: string | URL): Carrier {
  const controlUrl = new URL('/ws', origin)
  controlUrl.protocol = controlUrl.protocol === 'https:' ? 'wss:' : 'ws:'
  return {
    async openControl(on) {
      const socket = new WebSocket(controlUrl)
      const opened = Promise.withResolvers<ControlLink>()
      let ready = false
      let closed = false
      let timer: ReturnType<typeof setTimeout>
      function close() {
        if (closed) return
        closed = true
        clearTimeout(timer)
        socket.close()
        opened.reject(new Error(DISCONNECTED))
        on.close()
      }
      function expectHeartbeat() {
        clearTimeout(timer)
        timer = setTimeout(close, 30_000)
      }
      function send(text: string) {
        if (socket.readyState !== WebSocket.OPEN) throw new Error(DISCONNECTED)
        socket.send(text)
      }
      expectHeartbeat()
      socket.onopen = () => {
        try {
          send(JSON.stringify({ hello: {} }))
        } catch {
          close()
        }
      }
      socket.onerror = socket.onclose = close
      socket.onmessage = ({ data }) => {
        if (closed) return
        if (typeof data !== 'string') return close()
        try {
          if (!ready) {
            if (data.length > 1024) return close()
            const frame = JSON.parse(data)
            const connectionId = frame?.ready?.connection_id
            if (
              typeof connectionId !== 'string' ||
              !UUID.test(connectionId) ||
              Object.keys(frame).length !== 1 ||
              Object.keys(frame.ready).length !== 1
            )
              return close()
            ready = true
            expectHeartbeat()
            opened.resolve({ connectionId, send, bufferedAmount: () => socket.bufferedAmount, close })
          } else if (/^\s*\{\s*"ping"\s*:/.test(data)) {
            if (data.length > 1024 || socket.bufferedAmount > MAX_FRAME_BYTES - 64) return close()
            const frame = JSON.parse(data)
            if (Object.keys(frame).length !== 1 || !Number.isSafeInteger(frame.ping) || frame.ping < 0) return close()
            send(JSON.stringify({ pong: frame.ping }))
            expectHeartbeat()
          } else on.text(data)
        } catch {
          close()
        }
      }
      return opened.promise
    },
    async openStream(connectionId, open, on) {
      const url = new URL('/ws/stream', controlUrl)
      url.searchParams.set('connection_id', connectionId)
      const socket = new WebSocket(url)
      socket.binaryType = 'arraybuffer'
      const opened = Promise.withResolvers<StreamLink>()
      const timer = setTimeout(close, 30_000)
      let closed = false
      function close() {
        if (closed) return
        closed = true
        clearTimeout(timer)
        socket.close()
        opened.reject(new Error(DISCONNECTED))
        on.close()
      }
      socket.onopen = () => {
        clearTimeout(timer)
        try {
          socket.send(new TextEncoder().encode(open))
          opened.resolve({
            close,
            async send(frame) {
              if (socket.readyState !== WebSocket.OPEN) throw new Error(DISCONNECTED)
              if (socket.bufferedAmount + frame.length > MAX_FRAME_BYTES)
                throw new Error('Stream send exceeds protocol byte budget')
              socket.send(frame)
            }
          })
        } catch {
          close()
        }
      }
      socket.onerror = socket.onclose = close
      socket.onmessage = ({ data }) => {
        if (closed) return
        if (!(data instanceof ArrayBuffer)) return close()
        on.frame(new Uint8Array(data))
      }
      return opened.promise
    }
  }
}

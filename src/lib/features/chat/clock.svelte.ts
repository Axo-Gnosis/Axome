import type { ChatState } from '$lib/types/backend'
import { isActiveJob } from './jobs'

/** A clock shared by the selected transcript and its panels, idle when nothing is timing. */
export function useChatClock(getChat: () => ChatState | null): () => number {
  const ticking = $derived.by(() => {
    const live = getChat()?.live
    return (
      !!live &&
      (live.running ||
        live.jobs.some((job) => isActiveJob(job.status)) ||
        live.questions.some((ask) => ask.deadlineMs !== null))
    )
  })
  let now = $state(Date.now())
  $effect(() => {
    if (!ticking) return
    now = Date.now()
    const timer = setInterval(() => (now = Date.now()), 1000)
    return () => clearInterval(timer)
  })
  return () => now
}

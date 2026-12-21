// The new-chat hero's headline pairs. Which one shows depends on the clock, never on the chat.

export interface Greeting {
  header: string
  sub: string
  /** Talks about picking an agent, so it only fits when agents are on offer. */
  agents?: true
}

export type Bucket = 'anytime' | 'dawn' | 'late' | 'goblin' | 'weekend'

export const GREETINGS: Record<Bucket, readonly Greeting[]> = {
  anytime: [
    { header: 'Bench is clear.', sub: "Lay out the problem and pick who's on the tools.", agents: true },
    { header: 'Tools are warm.', sub: 'Bring a hunch, a traceback, or a whole rewrite.' },
    { header: 'Main quest or side quest?', sub: "Either way, the repo's open and axo's awake." },
    { header: "One more commit won't hurt.", sub: 'Famous last words. What are we getting into?' },
    {
      header: "Let's get into some good trouble.",
      sub: 'Ship something weird, fix something old, or tear it all down.'
    },
    { header: "Alright, what's the damage?", sub: 'New feature, weird bug, or that refactor from three weeks ago.' },
    { header: 'Start somewhere messy.', sub: 'A vague hunch is plenty to go on.' },
    { header: 'What are we cooking?', sub: 'Drop a half-baked idea, a nasty bug, or a blank slate.' },
    { header: "Let's build something worth keeping.", sub: "Start with a rough thought. We'll shape it from there." },
    { header: "What's been bugging you?", sub: 'Point axo at a file, a symptom, or a half-formed plan.' },
    { header: 'Fresh chat, clean slate.', sub: 'Zero bad decisions in this chat so far.' },
    { header: 'Time to make a dent.', sub: "Pick an agent, point at the mess, and let's go.", agents: true },
    { header: 'Show me what broke.', sub: "Or better yet, let's build something new to break." },
    { header: "Let's turn a hunch into code.", sub: "Explain it badly. We'll sort it out together." }
  ],
  dawn: [
    { header: 'Up before the compiler?', sub: 'Respect. Grab some coffee and tell axo the plan.' },
    { header: 'Who hurt you this early?', sub: 'Must be a good idea if it beat the alarm.' },
    { header: "The repo wasn't even awake yet.", sub: "Morning, early bird. What's on your mind?" },
    { header: 'First commit of the day.', sub: "Let's make it a clean one while the brain is fresh." },
    { header: 'Morning already?', sub: "Either you're way ahead of schedule or you never went to bed." },
    { header: "Sun's barely up.", sub: 'Quiet hours make for the best work. Where are we starting?' }
  ],
  late: [
    { header: 'Just one quick fix, right?', sub: 'Sure. We both know how this ends. What is it?' },
    { header: 'Burning the midnight oil.', sub: 'Point axo at the problem so you can actually get some sleep.' },
    { header: 'Night shift is open.', sub: 'Fewer distractions, slightly bolder refactors.' },
    { header: 'Closing out the day?', sub: 'Wrap up the loose end, or open a brand new rabbit hole.' },
    { header: 'Late-night brainwave?', sub: 'Get it into code before morning steals it.' }
  ],
  goblin: [
    { header: "Shouldn't you be asleep?", sub: "I won't tell if you won't. What couldn't wait till morning?" },
    { header: 'Bold hour to touch this repo.', sub: "Let's keep the diff small and the regrets smaller." },
    { header: 'This is a tomorrow problem.', sub: 'And yet here we both are. What are we fixing?' },
    { header: 'Past midnight, all ideas are good.', sub: "Okay, mostly questionable. Let's hear it anyway." },
    { header: 'Still here?', sub: 'The bug will wait until 9am, or we can squash it right now.' },
    { header: 'Go to bed after this one.', sub: "Deal? Alright, show me what we're working on." }
  ],
  weekend: [
    { header: 'Weekend side quest.', sub: 'No deadlines, just curiosity. What are we making?' },
    { header: 'Coding on the weekend?', sub: 'This better be the fun kind of project.' },
    { header: 'Off the clock, on the tools.', sub: "What's the passion project today?" }
  ]
}

/** The special buckets the local clock falls in: start inclusive, end exclusive. */
export function activeBuckets(now: Date): Bucket[] {
  const minutes = now.getHours() * 60 + now.getMinutes()
  const buckets: Bucket[] = []
  if (minutes >= 4 * 60 + 30 && minutes < 7 * 60 + 30) buckets.push('dawn')
  if (minutes >= 22 * 60 || minutes < 60) buckets.push('late')
  if (minutes >= 60 && minutes < 4 * 60 + 30) buckets.push('goblin')
  if (now.getDay() === 0 || now.getDay() === 6) buckets.push('weekend')
  return buckets
}

/**
 * Inside a special window it is an even roll between those lines and the anytime ones, so odd
 * hours stay varied. `avoid` is the pair shown last, skipped while there is another to show.
 */
export function pickGreeting(
  now: Date,
  random: () => number,
  options: { agents: boolean; avoid?: Greeting | null }
): Greeting {
  const usable = (pool: readonly Greeting[]) => pool.filter((greeting) => options.agents || !greeting.agents)
  const special = usable(activeBuckets(now).flatMap((bucket) => GREETINGS[bucket]))
  const pool = special.length && random() < 0.5 ? special : usable(GREETINGS.anytime)
  const fresh = pool.filter((greeting) => greeting !== options.avoid)
  const candidates = fresh.length ? fresh : pool
  return candidates[Math.min(candidates.length - 1, Math.floor(random() * candidates.length))]
}

// A window has one draft, and moving it to another folder rebuilds its view, so the pair it
// shows is kept here: the same one from the first look until the first message.
let current: Greeting | null = null
let last: Greeting | null = null

/** The draft's headline. `agents` says whether agent cards show beside it. */
export function draftGreeting(agents: boolean): Greeting {
  if (!current || (current.agents && !agents)) {
    current = pickGreeting(new Date(), Math.random, { agents, avoid: current ?? last })
  }
  return current
}

/** The draft was sent: the next one gets a new headline. */
export function retireGreeting(): void {
  if (!current) return
  last = current
  current = null
}

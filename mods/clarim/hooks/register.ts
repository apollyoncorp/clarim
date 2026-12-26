// Clarim bridge: takes messages from the Clarim hub on this computer, puts them in this chat, and hands
// the final answer back. The hub writes its port and token to `hub.json`; nothing leaves the machine.
import type { EngineInterface, Register } from 'claude-code'

type Incoming = { id: string; text: string; from?: string | null; turnId?: string; said?: boolean; entered?: boolean }
/** `proof` comes with every reply of the Clarim that wrote the file, and is never sent to it. */
type Hub = { url: string; token: string; proof: string }

const RETRY_MS = 3_000
/** One conversation takes a moment to give way to the next. */
const SWITCH_MS = 10_000
/** Delivered and not answered yet. A chat can be busy when a message arrives, so each one waits for its own turn. */
let waiting: Incoming[] = []
/** The turn that is going on in this chat. */
let turn = ''
/** It stopped until the person answers a question or a permission here. */
let stopped = false
/** The conversation that ended here, by `/clear`, `/resume` or because Claude Code is closing. */
let ended: { session: string; cleared: boolean } | undefined
/** The last thing the person said here was by voice: what the chat finds out later, by itself, is for their ears too. */
let byVoice = false
/** The next turn begins by itself, because work it had left running ended. */
let own = false
const ownTurns = new Set<string>()
/** What such a turn said, until nothing runs any more: "two of three are ready" is not worth reading. */
let news = ''
/** Why the turn that is open could not be answered. */
let failure = ''

const SPOKEN = [
  'This message was spoken and transcribed on this computer by Clarim, so a word may be misheard.',
  'The first paragraph of your final message is read aloud: one or two short plain sentences that answer it, details after.',
  'If you need tools first, begin with one short sentence saying what you will do: it is read aloud at once, so the person is not left in silence.',
  'Speech is enough for questions and ordinary work. It is not an approval to publish, push, merge, delete, spend, or send',
  'anything in the person\'s name: for those, ask them to confirm by typing in this chat.',
].join(' ')

async function findHub($: EngineInterface): Promise<Hub | undefined> {
  const home = (await $.env.get('CLARIM_HOME')) ?? `${(await $.env.get('HOME')) ?? (await $.env.get('USERPROFILE')) ?? ''}/.clarim`
  const raw = await $.fs.read(`${home}/hub.json`).catch(() => undefined)
  if (typeof raw !== 'string') return undefined
  try {
    const { port, token, proof } = JSON.parse(raw) as { port: number; token: string; proof: string }
    return typeof proof === 'string' ? { url: `http://127.0.0.1:${port}`, token, proof } : undefined
  } catch {
    return undefined
  }
}

async function listen($: EngineInterface): Promise<void> {
  let session = await $.session.id()
  const cwd = await $.session.cwd()
  for (;;) {
    // `/clear` and `/resume` change the conversation that is open here, and this goes on running.
    let now = await $.session.id()
    if (ended?.session === session) {
      for (let wait = 0; now === session && wait < SWITCH_MS; wait += 100) {
        await $.clock.sleep(100)
        now = await $.session.id()
      }
      // After `/clear` it is the same agent in a clean chat.
      if (ended.cleared && now !== session) await post($, 'moved', { from: session, to: now })
      ended = undefined
    }
    session = now
    const hub = await findHub($)
    const reply = hub && (await $.http
      .fetch(`${hub.url}/claude/next`, {
        method: 'POST',
        headers: { 'x-clarim-token': hub.token, 'content-type': 'application/json' },
        body: JSON.stringify({ session, cwd, holding: waiting.map(message => message.id) }),
        timeoutMs: 40_000,
      })
      .catch(() => undefined))
    // Without the proof, Clarim closed and another program has its door: nothing it says enters the chat.
    if (!reply || reply.headers['x-clarim-proof'] !== hub!.proof || (reply.status !== 200 && reply.status !== 204)) {
      await $.clock.sleep(RETRY_MS)
      continue
    }
    if (reply.status === 204) continue
    let message: Incoming
    try {
      message = JSON.parse(reply.text) as Incoming
    } catch {
      message = { id: '', text: '' }
    }
    if (typeof message?.id !== 'string' || !message.id || typeof message.text !== 'string') {
      await $.clock.sleep(RETRY_MS)
      continue
    }
    if (waiting.some(other => other.id === message.id)) continue
    waiting.push(message)
    if (!message.from) {
      byVoice = true
      news = ''
    }
    if (turn) void post($, 'say', { id: message.id, state: 'queued' })
    const behind = turn
    // What the person says while Claude works enters at the next step, as when it is typed: a change of mind is of no
    // use after the work is done. A message from another agent waits for its turn.
    const inside = !!turn && !message.from
    // The person's own speech enters as their words. A message from another agent does not: the model
    // reads it under the plugin's name, so it never counts as the person asking or approving.
    // Not awaited: in a busy chat it only settles when the message gets its turn, and the next one could not be received.
    $.prompt
      .submit(message.from ? { text: message.text } : { text: message.text, asUser: true, ...(inside && { wait: false }) })
      .then(sent => {
        if (sent.drop !== undefined) return refused($, message, sent.drop)
        // What was said while the chat was busy enters all together, and the turn only shows the last thing.
        if (inside && turn === behind) {
          if (!asked(turn)) void spoken($)
          began($, message)
        } else if (turn && turn !== behind) began($, message)
        else message.entered = true
      })
      .catch(error => answer($, message, '', String(error)))
  }
}

async function post($: EngineInterface, path: string, body: object): Promise<void> {
  const hub = await findHub($)
  if (hub === undefined) return
  const token = { 'x-clarim-token': hub.token }
  if ('text' in body) {
    // If Clarim broke, another program can have its door: words only go through it after the proof.
    const there = await $.http.fetch(`${hub.url}/here`, { headers: token }).catch(() => undefined)
    if (there?.headers['x-clarim-proof'] !== hub.proof) return
  }
  await $.http
    .fetch(`${hub.url}/claude/${path}`, {
      method: 'POST',
      headers: { ...token, 'content-type': 'application/json' },
      body: JSON.stringify(body),
    })
    .catch(() => undefined)
}

/** The last thing the person said in a turn: the answer is to it, and what came before is in the same answer. */
function asked(turn: string): Incoming | undefined {
  return waiting.filter(message => !message.from && message.turnId === turn).pop()
}

/** It goes to the model beside the message, and the person does not see it. */
async function spoken($: EngineInterface): Promise<void> {
  await $.session.append({ message: { type: 'user', content: [{ type: 'text', text: SPOKEN }] } }).catch(() => undefined)
}

function began($: EngineInterface, message: Incoming): void {
  if (message.turnId !== undefined) return
  message.turnId = turn
  void post($, 'say', { id: message.id, state: 'began' })
}

/** The chat did not take it. After Stop, only the person starts it again: their words wait for them in the text box. */
async function refused($: EngineInterface, message: Incoming, why: string): Promise<void> {
  const stands = /stopped/i.test(why)
  if (message.from) return answer($, message, '', stands ? 'halted' : why)
  const { text } = await $.prompt.read().catch(() => ({ text: '' }))
  const box = await $.prompt.fill({ text: text.trim() ? `\n${message.text}` : message.text, mode: 'append' }).catch(() => undefined)
  await answer($, message, '', stands ? (box?.isFilled ? 'held_in_box' : 'held') : 'aborted')
}

/** Whether a turn has this message. "sim" is not in "assim que terminar", which the person typed before it. */
function holds(turn: string, message: Incoming): boolean {
  if (message.from) return turn.includes(message.text)
  return `\n${turn}\n`.replace(/\s*\n\s*/g, '\n').includes(`\n${message.text.trim().replace(/\s*\n\s*/g, '\n')}\n`)
}

async function answer($: EngineInterface, message: Incoming, text: string, error?: string): Promise<void> {
  waiting = waiting.filter(other => other !== message)
  await post($, 'answer', { id: message.id, text, error })
}

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    const started = await next(e)
    // In a terminal opened by `clarim-hub claude`, the messages go in through the prompt. Both would say them twice.
    if (!(await $.env.get('CLARIM_TERMINAL'))) void listen($)
    return started
  })

  // The call that waits for messages has the id of the conversation that ends: it is let go at once.
  on('session.end', async ($, e, next) => {
    if (e.reason !== 'unload') {
      ended = { session: e.sessionId, cleared: e.reason === 'clear' }
      byVoice = false
      await post($, 'bye', { session: e.sessionId, moving: e.reason === 'clear' })
    }
    return next(e)
  })

  // Only what others send: the engine does not show a plugin its own messages here.
  on('prompt.submit', ($, e, next) => {
    if (['composer', 'bridge', 'sdk'].includes(e.origin.kind)) {
      byVoice = false
      news = ''
    }
    own = e.origin.kind === 'task-notification' && !turn
    return next(e)
  })

  on('turn.start', async ($, e, next) => {
    if (e.agentId === undefined) {
      turn = e.turnId
      if (own) ownTurns.add(e.turnId)
      own = false
      let voice = false
      for (const message of waiting) {
        if (message.turnId !== undefined || !(message.entered || holds(e.text, message))) continue
        began($, message)
        voice ||= !message.from
      }
      if (voice) await spoken($)
    }
    return next(e)
  })

  // The person is away from the screen: without this, a chat stopped at a permission looks like one that is thinking.
  on('session.state', ($, e, next) => {
    if (e.status === 'idle' && news) {
      const text = news
      news = ''
      void $.session.id().then(session => post($, 'news', { session, text }))
    }
    const message = waiting.find(message => message.turnId !== undefined)
    if (e.status === 'waiting' && message) void post($, 'say', { id: message.id, state: 'waiting' })
    if (e.status === 'busy' && stopped && message) void post($, 'say', { id: message.id, state: 'began' })
    stopped = e.status === 'waiting'
    return next(e)
  })

  // Reading aloud starts while the answer is still being written: the first thing said in the turn, and later the
  // first paragraph of a longer text. A single line between two tool calls is not read.
  on('turn.step', async function* ($, e, next) {
    let message: Incoming | undefined
    let text = ''
    let done = e.agentId !== undefined
    const say = () => {
      done = true
      message!.said = true
      void post($, 'say', { id: message!.id, text })
    }
    for await (const chunk of next(e)) {
      yield chunk
      // Only now: what entered with this step is told while the step starts.
      message ??= done ? undefined : asked(e.turnId)
      done ||= message === undefined
      // What was said before a tool call is whole. The call itself can take many seconds to be written.
      if (!done && chunk.kind === 'tool' && !message!.said && text.trim()) say()
      if (done || chunk.kind !== 'text') continue
      text += chunk.text
      // The headings at the top are read together with the paragraph after them.
      if (/\S\s*\n\s*\n\s*\S/.test(text.replace(/^(\s*#[^\n]*\n)+/, ''))) say()
    }
    if (!done && !message!.said && text.trim()) say()
  })

  // Which failure it was. The end of the turn only says that there was one.
  on('classic.StopFailure', ($, e, next) => {
    // This one has no word of its own.
    const full = e.last_assistant_message?.startsWith('Prompt is too long')
    if (e.agent_id === undefined) failure = full ? 'prompt_too_long' : e.error
    return next(e)
  })

  on('turn.complete', async ($, e, next) => {
    const done = await next(e)
    const error = e.reason === 'answer' ? undefined : (e.reason === 'error' && failure) || e.reason
    if (e.agentId === undefined) failure = ''
    if (turn === e.turnId) turn = ''
    if (ownTurns.delete(e.turnId) && byVoice && e.reason === 'answer') news = e.answer
    // Two things said in a row have one answer: it is read once.
    const last = asked(e.turnId)
    for (const message of waiting.filter(message => message.turnId === e.turnId)) {
      void answer($, message, message.from || message === last ? e.answer : '', error)
    }
    return done
  })
}

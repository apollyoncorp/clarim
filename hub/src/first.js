// Tells the terminal what was said before a tool call. Claude Code itself only tells it when the call is whole, and a
// long one takes many seconds to be written.
export const register = on => {
  on('turn.step', async function* ($, e, next) {
    let text = ''
    let done = e.agentId !== undefined || e.index > 0
    for await (const chunk of next(e)) {
      yield chunk
      if (done) continue
      if (chunk.kind === 'text') text += chunk.text
      if (chunk.kind !== 'tool') continue
      done = true
      if (text.trim()) void tell($, e.turnId, text)
    }
  })
}

async function tell($, turn, text) {
  const event = { hook_event_name: 'FirstWords', session_id: await $.session.id(), turn_id: turn, text }
  await $.process.run(KNOCK, { stdin: JSON.stringify(event) }).catch(() => undefined)
}

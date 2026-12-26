const { invoke } = window.__TAURI__.core
const { listen } = window.__TAURI__.event
const dock = document.querySelector('.dock')
const agents = new Map()
const menu = document.querySelector('.menu')
const TEXTS = {
  pt: {
    mine: 'Mostrar o que eu falo',
    theirs: 'Mostrar o que o agente fala',
    between: 'Mostrar recados entre agentes',
    shortcut: 'Mostrar o botão de chat',
    wake: 'Chamar pelo nome',
    aloud: 'Ler a resposta em voz alta',
    you: 'Você',
    think: 'Pensando',
    queue: 'Na fila deste chat',
    blocked: 'Esperando você',
    error: 'Não deu certo',
    options: 'Opções',
    open: name => `Abrir o chat: ${name}`,
    talk: name => `Tocar ou segurar para falar com ${name}`,
    from: name => `Recado de ${name}`,
    to: name => `Resposta para ${name}`,
    nothing: 'Sem resposta',
    closed: 'Este chat está fechado. Abra o chat no Claude e tente de novo.',
  },
  en: {
    mine: 'Show what I say',
    theirs: 'Show what the agent says',
    between: 'Show messages between agents',
    shortcut: 'Show the chat button',
    wake: 'Call by name',
    aloud: 'Read the answer aloud',
    you: 'You',
    think: 'Thinking',
    queue: 'In line in this chat',
    blocked: 'Waiting for you',
    error: 'It did not work',
    options: 'Options',
    open: name => `Open the chat: ${name}`,
    talk: name => `Tap or hold to talk to ${name}`,
    from: name => `Message from ${name}`,
    to: name => `Answer to ${name}`,
    nothing: 'No answer',
    closed: 'This chat is closed. Open it in Claude and try again.',
  },
}
let t = TEXTS.en
let options = { mine: true, theirs: true, between: true, shortcut: true, wake: false, aloud: true }
const HEADS = ['you', 'think', 'queue', 'blocked', 'error']

function add(agent, index) {
  const el = document.createElement('section')
  el.className = 'agent'
  el.dataset.s = 'idle'
  el.style.setProperty('--c', agent.color || '#c3ccd4')
  el.innerHTML = `<button type="button" class="tile"><span class="pic"></span><span class="cap"><span></span><kbd>${index + 1}</kbd></span></button>
    <button type="button" class="go"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 4h14a3 3 0 0 1 3 3v7a3 3 0 0 1-3 3h-7l-5 4v-4H5a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3z"/></svg></button>
    <div class="say" hidden><b></b><p></p></div>`
  const pic = el.querySelector('.pic')
  if (agent.photo) pic.append(Object.assign(new Image(), { src: agent.photo, alt: '', draggable: false }))
  else pic.append(Object.assign(document.createElement('span'), { textContent: agent.name[0] }))
  el.querySelector('.cap span').textContent = agent.name
  const go = el.querySelector('.go')
  go.setAttribute('aria-label', t.open(agent.name))
  go.onclick = () => openChat(agent.id)
  if (!agent.chat) go.remove()
  const tile = el.querySelector('.tile')
  tile.setAttribute('aria-label', t.talk(agent.name))
  tile.onpointerdown = event => {
    if (event.button) return
    tile.setPointerCapture(event.pointerId)
    invoke('press', { id: agent.id })
  }
  tile.oncontextmenu = toggle
  tile.onpointerup = tile.onpointercancel = () => invoke('lift')
  dock.insertBefore(el, dock.querySelector('.more'))
  agents.set(agent.id, { ...agent, el })
}

function openChat(id) {
  invoke('open_chat', { id }).catch(() => {
    draw(id, 'error', t.error, t.closed)
    if (agents.has(id)) agents.get(id).timer = setTimeout(() => back(id), 7000)
  })
}

/** The button to the chat stays on the face of the current conversation, and leaves two minutes after it ends. */
let leaving
function current(id, state) {
  if (state !== 'idle') for (const [other, { el }] of agents) el.classList.toggle('current', other === id)
  if (!agents.get(id)?.el.classList.contains('current')) return
  clearTimeout(leaving)
  if (state === 'idle') leaving = setTimeout(() => agents.get(id)?.el.classList.remove('current'), 120000)
}

/** The face whose balloon is open, or opens when the options close. */
let balloon
function draw(id, state, head, text) {
  if (!agents.has(id)) return
  current(id, state)
  const { el } = agents.get(id)
  cancelAnimationFrame(agents.get(id).frame)
  clearTimeout(agents.get(id).timer)
  el.dataset.s = state
  el.style.removeProperty('--v')
  const say = el.querySelector('.say')
  // One balloon at a time. The other faces keep their state.
  if (state !== 'idle' && (head || text)) balloon = id
  else if (balloon === id) balloon = undefined
  balloons()
  say.querySelector('b').textContent = head ?? ''
  say.querySelector('b').hidden = !head
  say.querySelector('p').textContent = text ?? ''
  fit()
}

/** While the options are open, nothing opens over them. */
function balloons() {
  for (const [id, { el }] of agents) el.querySelector('.say').hidden = !menu.hidden || id !== balloon
}

/** The words appear as they are spoken, and the ring follows the voice. */
function talk(id, { text, seconds, levels, from = 0, to = Infinity }) {
  draw(id, 'talk', '', options.theirs || !seconds ? ' ' : '')
  // Without the voice the text is always shown, and the person can scroll it.
  agents.get(id).el.querySelector('.say').classList.toggle('read', !seconds)
  const agent = agents.get(id)
  const words = text.split(' ')
  const start = performance.now()
  const step = now => {
    const t = (now - start) / 1000
    const p = agent.el.querySelector('p')
    // A long answer comes in parts, each with its own words.
    const count = Math.min(to, words.length) - from
    p.textContent = words.slice(0, from + Math.ceil(count * (t < seconds ? Math.min(1, t / seconds + .04) : 1))).join(' ')
    // Long answers scroll, so the words being spoken are always in sight.
    if (seconds) p.scrollTop = p.scrollHeight
    agent.el.style.setProperty('--v', levels[Math.floor(t * 20)] ?? 0)
    if (t < seconds) agent.frame = requestAnimationFrame(step)
  }
  agent.frame = requestAnimationFrame(step)
}

// The page's own menu would offer to reload it.
document.addEventListener('contextmenu', event => event.preventDefault())

let last = ''
function fit() {
  const open = !menu.hidden || [...agents.values()].some(({ el }) => !el.querySelector('.say').hidden)
  const width = open ? 440 : 140
  // Room for the two sizes a face can take, so the window does not jump while the ring moves.
  const height = Math.max(agents.size * 110 + 126, menu.hidden ? 0 : menu.offsetHeight + 40)
  if (last === `${width}x${height}`) return
  last = `${width}x${height}`
  invoke('fit', { width, height })
}

listen('state', ({ payload }) => {
  if (!agents.has(payload.id)) return
  agents.get(payload.id).now = payload
  face(payload)
})

/** What the face shows of its own conversation. A message between agents may cover it for a moment. */
function face(payload) {
  const { id, state, text } = payload
  if (state === 'talk') return talk(id, payload)
  // Without the words, the face alone shows that it is listening or thinking.
  const quiet = ['you', 'think', 'queue'].includes(state) && !options.mine
  draw(id, state, quiet || !HEADS.includes(state) ? '' : t[state], quiet ? '' : text)
}
const back = id => face(agents.get(id)?.now ?? { id, state: 'idle' })

listen('options', ({ payload }) => {
  options = payload
  for (const row of menu.querySelectorAll('[data-key]')) row.setAttribute('aria-checked', options[row.dataset.key])
})
listen('level', ({ payload }) => agents.get(payload.id)?.el.style.setProperty('--v', payload.level))
listen('between', ({ payload }) => {
  const [from, to] = [agents.get(payload.from), agents.get(payload.to)]
  // The person's own conversation is never covered.
  const taken = agent => ['you', 'talk'].includes(agent.el.dataset.s)
  if (!options.between || !from || !to) return
  if (payload.kind === 'sent') return taken(to) || draw(payload.to, 'think', t.from(from.name), payload.text)
  if (taken(from)) return
  draw(payload.from, 'wait', t.to(to.name), payload.text ?? t.nothing)
  from.timer = setTimeout(() => from.el.dataset.s === 'wait' && back(payload.from), 4000)
})

function toggle() {
  menu.hidden = !menu.hidden
  dock.querySelector('.more').setAttribute('aria-expanded', !menu.hidden)
  balloons()
  fit()
}

function build() {
  const more = Object.assign(document.createElement('button'), { type: 'button', className: 'more', onclick: toggle })
  more.setAttribute('aria-label', t.options)
  more.setAttribute('aria-expanded', false)
  more.append(...[0, 1, 2].map(() => document.createElement('i')))
  dock.append(more)
  rows()
}

function rows() {
  menu.replaceChildren()
  for (const key of ['mine', 'theirs', 'between', 'shortcut', 'wake', 'aloud']) {
    const row = Object.assign(document.createElement('button'), { type: 'button', className: 'row', textContent: t[key] })
    row.dataset.key = key
    row.setAttribute('role', 'switch')
    row.setAttribute('aria-checked', options[key])
    row.append(document.createElement('i'))
    row.onclick = () => {
      options[key] = !options[key]
      row.setAttribute('aria-checked', options[key])
      dock.classList.toggle('plain', !options.shortcut)
      invoke('choose', { options })
    }
    menu.append(row)
  }
  for (const agent of agents.values()) {
    if (!agent.chat) continue
    const row = Object.assign(document.createElement('button'), { type: 'button', className: 'row chat', textContent: t.open(agent.name) })
    row.onclick = () => { toggle(); openChat(agent.id) }
    menu.append(row)
  }
}

/** An agent entered, left or changed its name, photo or color while Clarim was open. */
async function update() {
  const list = await invoke('list')
  const states = new Map()
  for (const [id, old] of agents) {
    const agent = list.find(agent => agent.id === id)
    if (agent && ['name', 'color', 'photo', 'chat'].every(key => agent[key] === old[key])) continue
    cancelAnimationFrame(old.frame)
    clearTimeout(old.timer)
    old.el.remove()
    agents.delete(id)
    states.set(id, old.now)
  }
  list.forEach((agent, index) => {
    if (!agents.has(agent.id)) {
      add(agent, index)
      // It may be in the middle of a conversation.
      agents.get(agent.id).now = states.get(agent.id)
      back(agent.id)
    }
    const { el } = agents.get(agent.id)
    el.querySelector('kbd').textContent = index + 1
    dock.insertBefore(el, dock.querySelector('.more'))
  })
  rows()
  fit()
}
// With a list that could not be read, nothing was drawn. Now it can.
listen('agents', () => ready.then(drawn => drawn ? update() : location.reload()))

const ready = Promise.all([invoke('list'), invoke('options')]).then(([list, saved]) => {
  options = saved
  document.documentElement.lang = saved.language
  t = TEXTS[saved.language] ?? TEXTS.en
  dock.classList.toggle('plain', !options.shortcut)
  list.forEach(add)
  build()
  fit()
  return true
}).catch(error => { dock.textContent = error })

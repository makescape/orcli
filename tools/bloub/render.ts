// Renders Bloub's `orbit` state (https://github.com/jeremy-prt/bloub, MIT) into
// `assets/bloub-orbit.bin`, the frames termorcli draws on its opening screen.
//
//   git clone https://github.com/jeremy-prt/bloub /tmp/bloub
//   git -C /tmp/bloub checkout b4bb3c1b5f93c7b87a2e8d620f667c4093d97749
//   bun tools/bloub/render.ts /tmp/bloub
//
// The frames come from Bloub's own engine, sampled as its GIF export samples them: an engine
// started on the state, one frame every 1/20 s for 3 s. Each is then drawn on a 32 x 32 pixel
// grid as `BloubBot.vue` layers it: the back halves of the rings, the body with its eyes cut
// out, the front halves. A ring is at least one pixel wide.
//
// The file holds two sets of 60 frames, for a dark terminal (a cream body, as Bloub's own icon
// in a dark theme) then for a light one (its ink body). A frame is 32 rows of 32 pixels, each a
// big-endian RGB565 value; 0 is an empty pixel, where the terminal shows.
const [bloub] = process.argv.slice(2)
if (!bloub) throw new Error('usage: bun tools/bloub/render.ts <bloub checkout>')
const { BotEngine } = await import(`${bloub}/src/bot/engine.ts`)

const SIZE = 32
const FRAMES = 60
const STEP = 1 / 20
const SAMPLES = 6 // per pixel side
const HALF = 141 // half the square that holds every frame, in the engine's units
const CENTER_Y = 6
const BODIES = ['#f9f9f9', '#0a0a0c']

const engine = new BotEngine(100, 'orbit')
const frames = Array.from({ length: FRAMES }, (_, i) => engine.sample(i * STEP))

const numbers = (d: string) => (d.match(/-?\d+(\.\d+)?/g) ?? []).map(Number)
const rgb = (hex: string) => [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16))

/** The body's closed cubic path, flattened. */
function polygon(d: string) {
  const n = numbers(d)
  const points = [[n[0]!, n[1]!]]
  let [px, py] = [n[0]!, n[1]!]
  for (let at = 2; at + 5 < n.length; at += 6) {
    const [c1x, c1y, c2x, c2y, x, y] = n.slice(at, at + 6) as number[]
    for (let step = 1; step <= 12; step++) {
      const t = step / 12
      const u = 1 - t
      points.push([
        u * u * u * px + 3 * u * u * t * c1x + 3 * u * t * t * c2x + t * t * t * x,
        u * u * u * py + 3 * u * u * t * c1y + 3 * u * t * t * c2y + t * t * t * y
      ])
    }
    ;[px, py] = [x, y]
  }
  return points
}

function inside(points: number[][], x: number, y: number) {
  let crossed = false
  for (let i = 0, j = points.length - 1; i < points.length; j = i++) {
    const [xi, yi] = points[i]!
    const [xj, yj] = points[j]!
    if (yi! > y !== yj! > y && x < ((xj! - xi!) * (y - yi!)) / (yj! - yi!) + xi!) crossed = !crossed
  }
  return crossed
}

/** Whether (x, y) falls in an eye: a capsule (`capsulePath`) under its matrix. */
function inEye(eye: { d: string; matrix: string }, x: number, y: number) {
  const [a, b, c, d, e, f] = numbers(eye.matrix) as number[]
  const n = numbers(eye.d)
  const radius = n[2]!
  const [halfW, halfH] = [Math.abs(n[0]!), Math.abs(n[1]!) + radius]
  const det = a! * d! - b! * c!
  if (Math.abs(det) < 1e-9) return false
  const lx = (d! * (x - e!) - c! * (y - f!)) / det
  const ly = (-b! * (x - e!) + a! * (y - f!)) / det
  const qx = Math.max(Math.abs(lx) - (halfW - radius), 0)
  const qy = Math.max(Math.abs(ly) - (halfH - radius), 0)
  return qx * qx + qy * qy <= radius * radius
}

/** The segments of a ring's `M`/`L` path. */
function segments(d: string) {
  const out: number[][] = []
  let previous: number[] | null = null
  for (const [, command, x, y] of d.matchAll(/([ML])(-?\d+(?:\.\d+)?) (-?\d+(?:\.\d+)?)/g)) {
    const point = [Number(x), Number(y)]
    if (command === 'L' && previous) out.push([...previous, ...point])
    previous = point
  }
  return out
}

function near(lines: number[][], half: number, x: number, y: number) {
  return lines.some(([ax, ay, bx, by]) => {
    const [dx, dy] = [bx! - ax!, by! - ay!]
    const length = dx * dx + dy * dy
    const t = length ? Math.min(1, Math.max(0, ((x - ax!) * dx + (y - ay!) * dy) / length)) : 0
    const [ex, ey] = [ax! + t * dx - x, ay! + t * dy - y]
    return ex * ex + ey * ey <= half * half
  })
}

/** The colour of a ring's linear gradient at (x, y). */
function shade(grad: { x1: number; y1: number; x2: number; y2: number; stops: string[] }, x: number, y: number) {
  const [dx, dy] = [grad.x2 - grad.x1, grad.y2 - grad.y1]
  const along = Math.min(1, Math.max(0, ((x - grad.x1) * dx + (y - grad.y1) * dy) / (dx * dx + dy * dy)))
  const t = along * (grad.stops.length - 1)
  const at = Math.min(grad.stops.length - 2, Math.floor(t))
  const [from, to] = [rgb(grad.stops[at]!), rgb(grad.stops[at + 1]!)]
  return from.map((v, channel) => v + (to[channel]! - v) * (t - at))
}

const unit = (2 * HALF) / SIZE
const out = new DataView(new ArrayBuffer(BODIES.length * FRAMES * SIZE * SIZE * 2))
let offset = 0
for (const body of BODIES.map(rgb)) {
  for (const frame of frames) {
    const outline = polygon(frame.bodyPath)
    const rings = frame.arcs.map((arc: any) => ({
      arc,
      back: segments(arc.back),
      front: segments(arc.front),
      half: Math.max(arc.width / 2, unit * 0.5)
    }))
    for (let py = 0; py < SIZE; py++) {
      for (let px = 0; px < SIZE; px++) {
        const sum = [0, 0, 0, 0]
        for (let sy = 0; sy < SAMPLES; sy++) {
          for (let sx = 0; sx < SAMPLES; sx++) {
            const x = -HALF + (px + (sx + 0.5) / SAMPLES) * unit
            const y = CENTER_Y - HALF + (py + (sy + 0.5) / SAMPLES) * unit
            let colour: number[] | null = null
            let alpha = 0
            const paint = (c: number[], opacity: number) => {
              colour = colour ? colour.map((v, i) => v + (c[i]! - v) * opacity) : c
              alpha += (1 - alpha) * opacity
            }
            for (const ring of rings) {
              if (near(ring.back, ring.half, x, y)) paint(shade(ring.arc.grad, x, y), ring.arc.opacity)
            }
            if (inside(outline, x, y)) {
              const eye = frame.eyes.some((e: any) => e.alpha > 0.5 && inEye(e, x, y))
              // an eye is a hole: what is behind the body does not show through it
              colour = eye ? null : body
              alpha = eye ? 0 : frame.bodyAlpha
            }
            for (const ring of rings) {
              if (near(ring.front, ring.half, x, y)) paint(shade(ring.arc.grad, x, y), ring.arc.opacity)
            }
            if (colour) {
              const c = colour as number[]
              sum[0] += c[0]! * alpha
              sum[1] += c[1]! * alpha
              sum[2] += c[2]! * alpha
              sum[3] += alpha
            }
          }
        }
        let value = 0
        if (sum[3]! / (SAMPLES * SAMPLES) >= 0.5) {
          const [r, g, b] = [0, 1, 2].map((i) => Math.round(sum[i]! / sum[3]!))
          value = ((r! >> 3) << 11) | ((g! >> 2) << 5) | (b! >> 3) || 1
        }
        out.setUint16(offset, value)
        offset += 2
      }
    }
  }
}
await Bun.write(new URL('../../assets/bloub-orbit.bin', import.meta.url), out)

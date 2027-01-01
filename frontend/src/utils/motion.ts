import type { $Transition } from 'motion-v'

export const springSoft: $Transition = {
  type: 'spring',
  stiffness: 420,
  damping: 36,
  mass: 0.85,
}

export const springSnappy: $Transition = {
  type: 'spring',
  stiffness: 520,
  damping: 38,
  mass: 0.8,
}

export const springDrawer: $Transition = {
  type: 'spring',
  stiffness: 380,
  damping: 40,
  mass: 1,
}

export const fadeFast: $Transition = {
  duration: 0.18,
  ease: 'easeOut',
}

export const pageSpring: $Transition = {
  ...springSoft,
  opacity: { duration: 0.14, ease: 'easeOut' },
}

export const pageExit: $Transition = {
  duration: 0.12,
  ease: 'easeIn',
}

export function resolveMotionElement(value: unknown): HTMLElement | null {
  if (value instanceof HTMLElement) return value
  if (value && typeof value === 'object' && '$el' in value) {
    const element = (value as { $el?: unknown }).$el
    if (element instanceof HTMLElement) return element
  }
  return null
}

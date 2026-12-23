/**
 * One moment on two clocks. `wall` is the time of day, to show and to compare with the worker's times. It jumps
 * when the machine corrects it. `tick` only ever moves forward, so every wait is measured with it. It may stand
 * still while the machine sleeps, which makes a wait longer but never shorter.
 */
export type Moment = { wall: number; tick: number };

export const moment = (): Moment => ({ wall: Date.now(), tick: performance.now() });

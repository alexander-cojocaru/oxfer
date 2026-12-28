// Ids for connection attempts. The UI picks them, so that an attempt can be
// cancelled (`api.cancelConnect`) before `api.connect` has answered.

// Starts at the clock: a reloaded page must not reuse the id of an attempt
// that is still running in the backend.
let last = Date.now();

export function newAttempt(): number {
  return ++last;
}

/** Whether a call failed because the user cancelled it or dismissed its question. */
export function isCancelled(e: unknown): boolean {
  return typeof e === 'object' && e !== null && 'code' in e && e.code === 'cancelled';
}

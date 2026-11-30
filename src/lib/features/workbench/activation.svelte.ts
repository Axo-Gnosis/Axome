let activationSeq = $state(0)

/** A pending Files or Git reveal is valid while this token still matches. */
export function getActivationSeq(): number {
  return activationSeq
}

/** Each store compares the part of the foreground target it owns at commit time. */
export function commitActivation(previous: unknown, next: unknown, reactivated = false): void {
  if (previous !== next || reactivated) activationSeq += 1
}

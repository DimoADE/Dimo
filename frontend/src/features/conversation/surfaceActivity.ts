export type SurfaceVisibility = 'visible' | 'hidden' | 'prerender';

/**
 * Whether a mounted conversation surface should stay connected.
 *
 * A hidden window keeps the last answer. Codeg keeps open tabs alive in the
 * background so the idle sweep does not reap them and the next focus does not
 * resume every conversation. An off-screen surface drops activity once it has
 * been laid out (`hasLayout: true`) or after it has been seen, so off-screen
 * canvas nodes never stay permanently active on initial mount while zero-size
 * `display: none` tabs still wait to acquire layout before deactivating.
 */
export function nextSurfaceActive(input: {
  active: boolean;
  intersecting: boolean;
  visibilityState: SurfaceVisibility;
  seenVisible: boolean;
  hasLayout?: boolean;
}): { active: boolean; seenVisible: boolean } {
  if (input.visibilityState !== 'visible') {
    return { active: input.active, seenVisible: input.seenVisible };
  }
  if (input.intersecting) {
    return { active: true, seenVisible: true };
  }
  if (!input.seenVisible && !input.hasLayout) {
    return { active: input.active, seenVisible: false };
  }
  return { active: false, seenVisible: input.seenVisible };
}

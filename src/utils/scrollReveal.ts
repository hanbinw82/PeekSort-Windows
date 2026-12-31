const SCROLLING_ATTR = "data-ck-scrolling";
const IDLE_HIDE_DELAY_MS = 900;

let activeCleanup: (() => void) | null = null;

/**
 * Installs a single passive, capture-phase scroll listener on `window` so every
 * scrollable container in the app reveals its hairline scrollbar only while
 * actively scrolling (and hides it automatically after scrolling stops), matching
 * native macOS overlay scrollbar ergonomics with zero layout shift.
 */
export function installScrollRevealListener(idleDelayMs = IDLE_HIDE_DELAY_MS): () => void {
  if (typeof window === "undefined") {
    return () => {};
  }

  if (activeCleanup) {
    return activeCleanup;
  }

  const timers = new WeakMap<Element, ReturnType<typeof setTimeout>>();
  const activeElements = new Set<Element>();
  const deferredWhilePointerDown = new Set<Element>();
  let isPointerDown = false;

  const hideElement = (el: Element) => {
    const existing = timers.get(el);
    if (existing !== undefined) {
      clearTimeout(existing);
      timers.delete(el);
    }
    activeElements.delete(el);
    deferredWhilePointerDown.delete(el);
    if (el.getAttribute(SCROLLING_ATTR) === "true") {
      el.removeAttribute(SCROLLING_ATTR);
    }
  };

  const scheduleHide = (el: Element) => {
    const existing = timers.get(el);
    if (existing !== undefined) {
      clearTimeout(existing);
    }
    const timer = setTimeout(() => {
      timers.delete(el);
      if (!el.isConnected) {
        activeElements.delete(el);
        deferredWhilePointerDown.delete(el);
        return;
      }
      if (isPointerDown) {
        // Keep scrollbar thumb visible while the user may be holding/dragging it.
        deferredWhilePointerDown.add(el);
        return;
      }
      hideElement(el);
    }, idleDelayMs);
    timers.set(el, timer);
  };

  const onScroll = (event: Event) => {
    const rawTarget = event.target;
    const el =
      rawTarget === document
        ? document.documentElement
        : rawTarget instanceof Element
          ? rawTarget
          : null;
    if (!el || el.classList.contains("ck-no-scrollbar")) {
      return;
    }

    if (el.getAttribute(SCROLLING_ATTR) !== "true") {
      el.setAttribute(SCROLLING_ATTR, "true");
    }
    activeElements.add(el);
    deferredWhilePointerDown.delete(el);
    scheduleHide(el);
  };

  const onPointerDown = () => {
    isPointerDown = true;
  };

  const onPointerRelease = () => {
    if (!isPointerDown) return;
    isPointerDown = false;
    if (deferredWhilePointerDown.size === 0) return;
    const pending = Array.from(deferredWhilePointerDown);
    deferredWhilePointerDown.clear();
    for (const el of pending) {
      if (!el.isConnected) {
        activeElements.delete(el);
      } else {
        scheduleHide(el);
      }
    }
  };

  window.addEventListener("scroll", onScroll, { capture: true, passive: true });
  window.addEventListener("pointerdown", onPointerDown, { capture: true, passive: true });
  window.addEventListener("pointerup", onPointerRelease, { capture: true, passive: true });
  window.addEventListener("pointercancel", onPointerRelease, { capture: true, passive: true });
  window.addEventListener("blur", onPointerRelease);

  const cleanup = () => {
    window.removeEventListener("scroll", onScroll, true);
    window.removeEventListener("pointerdown", onPointerDown, true);
    window.removeEventListener("pointerup", onPointerRelease, true);
    window.removeEventListener("pointercancel", onPointerRelease, true);
    window.removeEventListener("blur", onPointerRelease);

    for (const el of Array.from(activeElements)) {
      hideElement(el);
    }
    activeElements.clear();
    deferredWhilePointerDown.clear();
    if (activeCleanup === cleanup) {
      activeCleanup = null;
    }
  };

  activeCleanup = cleanup;
  return cleanup;
}

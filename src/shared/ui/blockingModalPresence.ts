let activeBlockingModalCount = 0;
const blockingModalListeners = new Set<() => void>();

function emitBlockingModalChange(): void {
  for (const listener of blockingModalListeners) {
    listener();
  }
}

export function getBlockingModalOpenSnapshot(): boolean {
  return activeBlockingModalCount > 0;
}

export function subscribeBlockingModalOpen(listener: () => void): () => void {
  blockingModalListeners.add(listener);
  return () => {
    blockingModalListeners.delete(listener);
  };
}

export function enterBlockingModalPresence(): () => void {
  activeBlockingModalCount += 1;
  if (activeBlockingModalCount === 1) emitBlockingModalChange();
  let released = false;
  return () => {
    if (released) return;
    released = true;
    activeBlockingModalCount = Math.max(0, activeBlockingModalCount - 1);
    if (activeBlockingModalCount === 0) emitBlockingModalChange();
  };
}

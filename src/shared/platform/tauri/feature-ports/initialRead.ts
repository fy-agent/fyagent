// The native window reloads after 15 s without a usable surface. Leave room
// for the catalog's one query retry and for rendering the retry controls.
// Only use this for read-only startup calls. A late IPC response must not
// update the active project, and a write must never be replayed here.
export async function initialRead<T>(pending: Promise<T>): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const deadline = new Promise<never>((_, reject) => {
    timer = setTimeout(
      () => reject(new Error("Startup read timed out")),
      3_000,
    );
  });
  try {
    return await Promise.race([pending, deadline]);
  } finally {
    clearTimeout(timer);
  }
}

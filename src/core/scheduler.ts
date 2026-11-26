export function scheduleFrame(task: () => void): () => void {
  let handle = 0;
  handle = requestAnimationFrame(() => {
    handle = 0;
    task();
  });
  return () => {
    if (handle !== 0) cancelAnimationFrame(handle);
  };
}
export function runContextOperation(
  work: () => Promise<void>,
  onSuccess: () => void,
  onFailure: () => void,
): void {
  try {
    void work().then(onSuccess).catch(onFailure);
  } catch {
    onFailure();
  }
}

export function createConfirmation(onChange: (confirming: boolean) => void): {
  confirm: () => boolean;
  reset: () => void;
} {
  let timer: number | null = null;
  const reset = (): void => {
    if (timer !== null) window.clearTimeout(timer);
    timer = null;
    onChange(false);
  };
  return {
    reset,
    confirm: () => {
      if (timer !== null) {
        reset();
        return true;
      }
      onChange(true);
      timer = window.setTimeout(reset, 5000);
      return false;
    },
  };
}

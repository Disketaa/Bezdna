export function validateAttribute(
  element: HTMLElement,
  name: string,
  previous: string | null,
  value: string | null,
  supported: readonly string[],
): void {
  if (value !== null && !supported.includes(value)) {
    if (previous === null) element.removeAttribute(name);
    else element.setAttribute(name, previous);
  }
}

export function setValidatedAttribute(
  element: HTMLElement,
  name: string,
  value: string,
  supported: readonly string[],
): void {
  if (!supported.includes(value)) throw new RangeError(`Unsupported ${name}: ${value}`);
  element.setAttribute(name, value);
}

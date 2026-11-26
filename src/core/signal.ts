export type Unsubscribe = () => void;

export interface Signal<T> {
  (): T;
  set(value: T): void;
  update(fn: (value: T) => T): void;
  subscribe(fn: (value: T) => void): Unsubscribe;
}

export function signal<T>(initial: T): Signal<T> {
  const subscribers = new Set<(value: T) => void>();
  let value = initial;

  const read = (() => value) as Signal<T>;

  read.set = (next: T): void => {
    if (Object.is(next, value)) return;
    value = next;
    for (const fn of subscribers) fn(value);
  };

  read.update = (fn: (value: T) => T): void => {
    read.set(fn(value));
  };

  read.subscribe = (fn: (value: T) => void): Unsubscribe => {
    subscribers.add(fn);
    return () => subscribers.delete(fn);
  };

  return read;
}
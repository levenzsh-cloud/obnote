type Result<T> = { ok: true; value: T } | { ok: false; error: string };
async function load<T>(value: T): Promise<Result<T>> { return { ok: true, value }; }
export const result = (async () => {
  const r = await load<number[]>([1, 2, 3]);
  return r.ok ? r.value.reduce((a, b) => a + b, 0) : -1;
})();

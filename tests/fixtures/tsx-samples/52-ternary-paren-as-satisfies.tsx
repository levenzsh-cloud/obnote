const v: unknown = "hello";
const cfg = true
  ? ({ theme: "dark" } satisfies Record<string, string>)
  : ({ theme: "light" } as const);
const len = true ? ((v as string).length) : 0;
const maybe: string | null = "x";
const nonNull = true ? (maybe!.length) : 0;
function id<T>(x: T): T {
  return x;
}
const generic = true ? (id<string>("g")) : "h";
export const result = [cfg.theme, len, nonNull, generic];

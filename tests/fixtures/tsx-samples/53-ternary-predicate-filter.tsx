const raw: unknown[] = ["a", 1, "b"];
const strings = true
  ? raw.filter((f): f is string => typeof f === "string")
  : [];
const call = (g: () => string) => g();
const viaReturn = true ? call((): string => "ret") : "other";
const readonly = 3;
const identity = (n: number) => n;
const viaReadonly = true ? identity(readonly) : 0;
export const result = [strings.join(","), viaReturn, viaReadonly];

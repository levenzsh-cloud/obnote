function* gen(): Generator<number> { yield 1; yield 2; yield 3; }
export const result = [...gen()];
